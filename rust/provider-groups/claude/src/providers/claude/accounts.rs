//! Saved Claude Code logins. Only OAuth credentials and account identity move;
//! projects, MCP secrets, preferences, and Claude Desktop data stay in place.

mod login;

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{atomic_file, secure_file};

pub use login::{begin_login, cancel_login, cleanup_abandoned_logins, login, require_cli_closed};

/// Serializes account changes with our own OAuth and CLI token refreshes.
pub static CREDENTIAL_OPERATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Read a selected saved login's usage without activating it in Claude Code.
pub async fn fetch_usage(
    id: &str,
) -> Result<crate::core::ProviderFetchResult, crate::core::ProviderError> {
    super::oauth::ClaudeOAuthFetcher::new()
        .fetch_account(id)
        .await
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeAccount {
    pub id: String,
    pub email: String,
    pub organization: Option<String>,
    pub plan: Option<String>,
    pub is_active: bool,
    pub is_saved: bool,
}

// Never serialize these objects across the invoke bridge or log them.
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedLogin {
    oauth: Value,
    identity: Value,
}

impl SavedLogin {
    fn id(&self) -> io::Result<String> {
        identity_id(&self.identity)
    }

    fn validate(&self) -> io::Result<()> {
        self.id()?;
        required_string(&self.identity, "emailAddress")?;
        required_string(&self.oauth, "accessToken")?;
        required_string(&self.oauth, "refreshToken")?;
        Ok(())
    }

    fn summary(&self, active: bool, saved: bool) -> io::Result<ClaudeAccount> {
        Ok(ClaudeAccount {
            id: self.id()?,
            email: required_string(&self.identity, "emailAddress")?.to_owned(),
            organization: self.identity["organizationName"]
                .as_str()
                .map(str::to_owned),
            plan: self.oauth["subscriptionType"].as_str().map(str::to_owned),
            is_active: active,
            is_saved: saved,
        })
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Store {
    accounts: Vec<SavedLogin>,
    /// Account whose tokens CodexBar last installed into Claude Code. Its
    /// saved copy shares a refresh-token chain with Claude Code, so CodexBar
    /// must not rotate it without reading Claude Code's credentials. Older
    /// builds ignore this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    installed_in_claude_code: Option<String>,
    /// Accounts whose saved login came from a fresh sign-in CodexBar ran in
    /// its own isolated config, so no Claude Code login shares its refresh
    /// token chain. Stores from older builds have no list, which means their
    /// provenance is unknown and they are never used for standalone usage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    isolated_accounts: Vec<String>,
}

pub struct AccountManager {
    root: PathBuf,
    config_dir: PathBuf,
    config_file: PathBuf,
}

/// Opaque, comparable snapshot of the standalone saved credentials. The shell
/// can tell whether what the next fetch sends changed without receiving the
/// credential values; `Debug` prints no fields.
#[derive(Clone, PartialEq)]
pub struct StandaloneUsageCredentialsSnapshot(Option<(String, Value)>);

impl std::fmt::Debug for StandaloneUsageCredentialsSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StandaloneUsageCredentialsSnapshot")
    }
}

pub fn config_dir() -> io::Result<PathBuf> {
    if let Some(dir) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|v| !v.is_empty()) {
        let path = PathBuf::from(dir);
        if !path.is_absolute() {
            return Err(io::Error::other(
                "CLAUDE_CONFIG_DIR must be an absolute path.",
            ));
        }
        return Ok(path);
    }
    dirs::home_dir()
        .map(|p| p.join(".claude"))
        .ok_or_else(|| io::Error::other("Home directory not found."))
}

#[cfg(test)]
static TEST_ROOT_OVERRIDE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

#[cfg(test)]
pub(super) fn set_test_root_override(root: PathBuf) {
    if TEST_ROOT_OVERRIDE.set(root).is_err() {
        // The first root wins; child tests set it once per process.
    }
}

impl AccountManager {
    pub fn new() -> io::Result<Self> {
        let config_dir = config_dir()?;
        let config_file = if std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|v| !v.is_empty()) {
            config_dir.join(".claude.json")
        } else {
            dirs::home_dir()
                .ok_or_else(|| io::Error::other("Home directory not found."))?
                .join(".claude.json")
        };
        #[cfg(test)]
        let root = match TEST_ROOT_OVERRIDE.get() {
            Some(root) => root.clone(),
            None => dirs::config_dir()
                .ok_or_else(|| io::Error::other("Configuration directory not found."))?
                .join("CodexBar/claude-accounts"),
        };
        #[cfg(not(test))]
        let root = dirs::config_dir()
            .ok_or_else(|| io::Error::other("Configuration directory not found."))?
            .join("CodexBar/claude-accounts");
        Ok(Self {
            root,
            config_dir,
            config_file,
        })
    }

    fn load(&self) -> io::Result<Store> {
        let path = self.root.join("accounts.json");
        match secure_file::read_string(&path) {
            Ok(data) => serde_json::from_str(&data).map_err(|_| {
                io::Error::other(
                    "Saved Claude accounts are unreadable. The existing file has been preserved.",
                )
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Store::default()),
            Err(e) => Err(e),
        }
    }

    fn save(&self, store: &Store) -> io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        let path = self.root.join("accounts.json");
        let temp = self.root.join(format!("{}.tmp", Uuid::new_v4()));
        let result = (|| {
            secure_file::write_string(
                &temp,
                &serde_json::to_string(store).map_err(io::Error::other)?,
            )?;
            atomic_file::replace_staged(&temp, &path)
        })();
        if result.is_err() {
            let _cleanup = std::fs::remove_file(temp);
        }
        result
    }

    pub fn list(&self) -> io::Result<Vec<ClaudeAccount>> {
        self.list_with_consent(super::claude_code_consent())
    }

    fn list_with_consent(&self, consent: bool) -> io::Result<Vec<ClaudeAccount>> {
        let store = self.load()?;
        let current = if consent {
            read_login(&self.config_dir, &self.config_file)?
        } else {
            None
        };
        // Without credential-read consent, activity is unknown. Stale identity
        // metadata or unrelated credential entries cannot prove a live login.
        // Leave saved accounts switchable; selecting the current one is a no-op.
        let active = current.as_ref().map(SavedLogin::id).transpose()?;
        let mut accounts = store
            .accounts
            .iter()
            .map(|a| a.summary(active.as_ref() == a.id().ok().as_ref(), true))
            .collect::<io::Result<Vec<_>>>()?;
        if let Some(current) = current
            && !accounts.iter().any(|a| Some(&a.id) == active.as_ref())
        {
            accounts.insert(0, current.summary(true, false)?);
        }
        Ok(accounts)
    }

    pub fn save_current(&self) -> io::Result<()> {
        let current = read_login(&self.config_dir, &self.config_file)?.ok_or_else(|| {
            io::Error::other("No Claude Code subscription login found. Add an account first.")
        })?;
        let mut store = self.load()?;
        import_into(&mut store, current, true)?;
        self.save(&store)
    }

    fn set_installed_in_claude_code(&self, id: Option<&str>) -> io::Result<()> {
        let mut store = self.load()?;
        if let Some(id) = id {
            // An installed login shares Claude Code's chain, so it is never isolated.
            store.isolated_accounts.retain(|known| known != id);
        }
        store.installed_in_claude_code = id.map(str::to_owned);
        self.save(&store)
    }

    /// The only saved account CodexBar may use for usage without reading
    /// Claude Code's own credentials. It must have been saved from a fresh
    /// isolated sign-in and never installed into Claude Code, so nothing else
    /// rotates its refresh token. `None` unless there is exactly one
    /// non-installed account, because without that consent the active login
    /// is unknown.
    pub(super) fn standalone_usage_credentials(&self) -> io::Result<Option<(String, Value)>> {
        let Store {
            accounts,
            installed_in_claude_code: installed,
            isolated_accounts,
        } = self.load()?;
        let mut candidates = accounts
            .into_iter()
            .filter_map(|account| {
                let id = account.id().ok()?;
                (Some(id.as_str()) != installed.as_deref()).then_some((id, account))
            })
            .collect::<Vec<_>>();
        if candidates.len() != 1 {
            tracing::debug!(
                candidates = candidates.len(),
                "No single standalone saved Claude account to use for usage"
            );
            return Ok(None);
        }
        let (id, account) = candidates.remove(0);
        if !isolated_accounts.contains(&id) {
            tracing::debug!("Saved Claude account has unknown provenance; not used for usage");
            return Ok(None);
        }
        Ok(Some((id, account.oauth)))
    }

    /// Comparable, redacted snapshot of `standalone_usage_credentials`.
    pub fn standalone_usage_credentials_snapshot(
        &self,
    ) -> io::Result<StandaloneUsageCredentialsSnapshot> {
        Ok(StandaloneUsageCredentialsSnapshot(
            self.standalone_usage_credentials()?,
        ))
    }

    /// Display fields (never credentials) of one saved account.
    pub(super) fn saved_summary(&self, id: &str) -> Option<ClaudeAccount> {
        let store = self.load().ok()?;
        let account = store
            .accounts
            .iter()
            .find(|account| account.id().ok().as_deref() == Some(id))?;
        account.summary(false, true).ok()
    }

    /// Resolve this account only. The active login may have newer credentials
    /// than its saved copy after Claude Code rotates its token.
    pub(super) fn usage_credentials(&self, id: &str) -> io::Result<(Value, bool)> {
        if let Ok(Some(current)) = read_login(&self.config_dir, &self.config_file)
            && current.id()? == id
        {
            return Ok((current.oauth, true));
        }
        self.load()?
            .accounts
            .into_iter()
            .find(|account| account.id().ok().as_deref() == Some(id))
            .map(|account| (account.oauth, false))
            .ok_or_else(|| io::Error::other("Saved Claude account not found."))
    }

    pub(super) fn usage_source_path(&self) -> PathBuf {
        self.root.join("accounts.json")
    }

    pub(super) fn current_account_id(&self) -> io::Result<Option<String>> {
        let config = read_object(&self.config_file)?;
        let Some(identity) = config.get("oauthAccount").filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        identity_id(identity).map(Some)
    }

    /// Update the already-saved account identified before a token refresh.
    /// The refreshed OAuth fields are merged into the saved blob so account
    /// metadata remains intact, and an unknown identity is ignored rather
    /// than creating a new saved account.
    pub(super) fn update_saved_oauth(
        &self,
        account_id: &str,
        refreshed_oauth: &Value,
    ) -> io::Result<()> {
        required_string(refreshed_oauth, "accessToken")?;
        required_string(refreshed_oauth, "refreshToken")?;
        let mut store = self.load()?;
        let Some(saved) = store
            .accounts
            .iter_mut()
            .find(|account| account.id().ok().as_deref() == Some(account_id))
        else {
            return Ok(());
        };
        let saved_oauth = saved
            .oauth
            .as_object_mut()
            .ok_or_else(|| io::Error::other("Saved Claude OAuth data is invalid."))?;
        for key in [
            "accessToken",
            "refreshToken",
            "expiresAt",
            "scopes",
            "rateLimitTier",
        ] {
            if let Some(value) = refreshed_oauth.get(key).filter(|value| !value.is_null()) {
                saved_oauth.insert(key.to_string(), value.clone());
            }
        }
        saved.validate()?;
        self.save(&store)
    }

    /// Save a fresh sign-in made by CodexBar in its own isolated config.
    pub fn import(&self, login: SavedLogin) -> io::Result<()> {
        let mut store = self.load()?;
        import_into(&mut store, login, false)?;
        self.save(&store)
    }

    /// Repair this login without selecting a different active account.
    pub fn reauthenticate(&self, id: &str, login: SavedLogin) -> io::Result<()> {
        login.validate()?;
        if login.id()? != id {
            return Err(io::Error::other(
                "Sign in with the same Claude account and organization to refresh this login.",
            ));
        }
        let mut store = self.load()?;
        let current = read_login(&self.config_dir, &self.config_file)?;
        let active = current
            .as_ref()
            .is_some_and(|account| account.id().ok().as_deref() == Some(id));
        if !active
            && !store
                .accounts
                .iter()
                .any(|account| account.id().ok().as_deref() == Some(id))
        {
            return Err(io::Error::other("Saved Claude account not found."));
        }
        let oauth = login.oauth.clone();
        import_into(&mut store, login, active)?;
        self.save(&store)?;
        if active && self.current_account_id()?.as_deref() == Some(id) {
            let path = self.config_dir.join(".credentials.json");
            let mut credentials = read_object(&path)?;
            credentials["claudeAiOauth"] = oauth;
            let staged = stage_json(&path, &credentials)?;
            if let Err(error) = atomic_file::replace_staged(&staged, &path) {
                let _cleanup = std::fs::remove_file(staged);
                return Err(error);
            }
            super::clear_account_caches(&path);
        }
        super::clear_account_caches(&self.root.join("accounts.json"));
        Ok(())
    }

    pub fn remove(&self, id: &str) -> io::Result<()> {
        let mut store = self.load()?;
        store
            .accounts
            .retain(|a| a.id().ok().as_deref() != Some(id));
        if store.installed_in_claude_code.as_deref() == Some(id) {
            store.installed_in_claude_code = None;
        }
        store.isolated_accounts.retain(|known| known != id);
        self.save(&store)
    }

    pub fn switch(&self, id: &str) -> io::Result<()> {
        let mut store = self.load()?;
        let target = store
            .accounts
            .iter()
            .find(|a| a.id().ok().as_deref() == Some(id))
            .cloned()
            .ok_or_else(|| io::Error::other("Saved Claude account not found."))?;
        target.validate()?;
        // Once this login is Claude Code's, its refresh chain is shared and it is
        // no longer a standalone candidate. Persist that with the save below,
        // before the credentials change, so a later marker write cannot leave it isolated.
        store.isolated_accounts.retain(|known| known != id);
        if let Some(current) = read_login(&self.config_dir, &self.config_file)? {
            if current.id()? == id {
                self.set_installed_in_claude_code(Some(id))?;
                return Ok(());
            }
            // Preserve the latest refresh token before replacing the active login.
            // This copy is Claude Code's chain, so it loses isolated provenance.
            upsert_shared(&mut store, current)?;
            self.save(&store)?;
        } else if let Err(error) = self.save(&store) {
            tracing::warn!(%error, "Could not record the switch before changing Claude Code's login");
        }
        let credential_path = self.config_dir.join(".credentials.json");
        let old_credentials = read_object(&credential_path)?;
        let mut credentials = old_credentials.clone();
        let mut config = read_object(&self.config_file)?;
        credentials["claudeAiOauth"] = target.oauth;
        config["oauthAccount"] = target.identity;
        // Stage both files before touching either destination. Config is only
        // metadata; on failure restore credentials while retaining both logins.
        std::fs::create_dir_all(&self.config_dir)?;
        let staged_credentials = stage_json(&credential_path, &credentials)?;
        let staged_config = match stage_json(&self.config_file, &config) {
            Ok(path) => path,
            Err(e) => {
                let _cleanup = std::fs::remove_file(staged_credentials);
                return Err(e);
            }
        };
        if let Err(e) = atomic_file::replace_staged(&staged_credentials, &credential_path) {
            let _cleanup = std::fs::remove_file(staged_credentials);
            let _cleanup = std::fs::remove_file(staged_config);
            return Err(e);
        }
        if let Err(e) = atomic_file::replace_staged(&staged_config, &self.config_file) {
            let _cleanup = std::fs::remove_file(staged_config);
            let restored = stage_json(&credential_path, &old_credentials).and_then(|p| {
                let result = atomic_file::replace_staged(&p, &credential_path);
                if result.is_err() {
                    let _cleanup = std::fs::remove_file(p);
                }
                result
            });
            return Err(io::Error::other(if restored.is_ok() {
                format!("Could not update Claude identity; the previous login was restored: {e}")
            } else {
                "Claude identity update failed. Both accounts remain saved; close Claude Code and retry switching.".into()
            }));
        }
        super::clear_account_caches(&credential_path);
        // Best-effort: the switch itself already succeeded.
        if let Err(error) = self.set_installed_in_claude_code(Some(id)) {
            tracing::warn!(%error, "Claude account switched but its shared-login marker was not saved");
        }
        Ok(())
    }
}

fn upsert(store: &mut Store, login: SavedLogin) -> io::Result<()> {
    let id = login.id()?;
    if let Some(old) = store
        .accounts
        .iter_mut()
        .find(|a| a.id().ok().as_deref() == Some(id.as_str()))
    {
        *old = login;
    } else {
        store.accounts.push(login);
    }
    Ok(())
}

/// Store a copy of Claude Code's live login. That copy shares its refresh
/// chain with Claude Code, so the account loses isolated provenance.
fn upsert_shared(store: &mut Store, login: SavedLogin) -> io::Result<()> {
    let id = login.id()?;
    upsert(store, login)?;
    store.isolated_accounts.retain(|known| known != &id);
    Ok(())
}

/// Record a login in `store` without writing it. `installed` means the login
/// is Claude Code's live login, which CodexBar copies; otherwise it is a fresh
/// sign-in made in CodexBar's isolated config.
fn import_into(store: &mut Store, login: SavedLogin, installed: bool) -> io::Result<()> {
    login.validate()?;
    let id = login.id()?;
    if installed {
        upsert_shared(store, login)?;
        store.installed_in_claude_code = Some(id);
    } else {
        upsert(store, login)?;
        // A new sign-in is a new refresh-token chain, not Claude Code's.
        if store.installed_in_claude_code.as_deref() == Some(id.as_str()) {
            store.installed_in_claude_code = None;
        }
        if !store.isolated_accounts.contains(&id) {
            store.isolated_accounts.push(id);
        }
    }
    Ok(())
}

fn required_string<'a>(object: &'a Value, key: &str) -> io::Result<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| io::Error::other(format!("Claude login is missing {key}. Sign in again.")))
}

fn identity_id(identity: &Value) -> io::Result<String> {
    let account = required_string(identity, "accountUuid")?;
    let org = required_string(identity, "organizationUuid")?;
    Ok(format!("{account}:{org}"))
}

fn read_object(path: &Path) -> io::Result<Value> {
    match std::fs::read(path) {
        Ok(data) => {
            let value: Value = serde_json::from_slice(&data).map_err(|_| {
                io::Error::other("Claude configuration is invalid JSON; it has not been changed.")
            })?;
            if !value.is_object() {
                return Err(io::Error::other("Claude configuration must be an object."));
            }
            Ok(value)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(json!({})),
        Err(e) => Err(e),
    }
}

fn read_login(dir: &Path, config: &Path) -> io::Result<Option<SavedLogin>> {
    let credentials = read_object(&dir.join(".credentials.json"))?;
    let Some(oauth) = credentials.get("claudeAiOauth").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let config = read_object(config)?;
    // A sign-out can also keep the OAuth entry with a blank access token. That
    // is no login, and treating it as broken would hide and block saved
    // accounts. A login that still has an access token stays an error if it
    // is incomplete, so switching never overwrites it.
    if required_string(oauth, "accessToken").is_err() {
        return Ok(None);
    }
    let login = SavedLogin {
        oauth: oauth.clone(),
        identity: config["oauthAccount"].clone(),
    };
    login.validate()?;
    Ok(Some(login))
}

fn stage_json(path: &Path, value: &Value) -> io::Result<PathBuf> {
    use std::io::Write;
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(value).map_err(io::Error::other)?)?;
        file.sync_all()
    })();
    if let Err(e) = result {
        let _cleanup = std::fs::remove_file(&temp);
        return Err(e);
    }
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_credentials_keep_inactive_accounts_separate_and_prefer_live_active_token() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("one", "org", "old-one")).unwrap();
        manager.import(login("two", "org", "two-token")).unwrap();
        activate(&manager, &login("one", "org", "fresh-one"));
        let path = manager.config_dir.join(".credentials.json");
        let before = std::fs::read(&path).unwrap();
        let (active, is_active) = manager.usage_credentials("one:org").unwrap();
        assert!(is_active);
        assert_eq!(active["accessToken"], "fresh-one");
        let (inactive, is_active) = manager.usage_credentials("two:org").unwrap();
        assert!(!is_active);
        assert_eq!(inactive["accessToken"], "two-token");
        super::super::oauth::ClaudeOAuthFetcher::new().persist_refreshed_state(
            &super::super::oauth::ClaudeOAuthCredentials {
                access_token: "new-two".into(),
                refresh_token: Some("new-refresh-two".into()),
                expires_at: Some(chrono::Utc::now() + chrono::Duration::hours(1)),
                scopes: vec!["user:profile".into()],
                rate_limit_tier: None,
            },
            Some(&manager),
            Some("two:org"),
            false,
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(
            manager.usage_credentials("two:org").unwrap().0["refreshToken"],
            "new-refresh-two"
        );
        assert!(manager.usage_credentials("missing:org").is_err());
    }

    fn login(account: &str, org: &str, token: &str) -> SavedLogin {
        SavedLogin {
            oauth: json!({"accessToken":token,"refreshToken":format!("refresh-{token}"),"expiresAt":9999999999999_i64,"subscriptionType":"max"}),
            identity: json!({"accountUuid":account,"organizationUuid":org,"emailAddress":"same@example.com","organizationName":org}),
        }
    }

    fn manager(dir: &Path) -> AccountManager {
        let config_dir = dir.join("cli");
        std::fs::create_dir_all(&config_dir).unwrap();
        AccountManager {
            root: dir.join("store"),
            config_file: config_dir.join(".claude.json"),
            config_dir,
        }
    }

    fn activate(manager: &AccountManager, login: &SavedLogin) {
        std::fs::write(manager.config_dir.join(".credentials.json"), json!({"claudeAiOauth":login.oauth,"mcpOAuth":{"secret":"preserved"},"pluginSecrets":{"x":"secret"}}).to_string()).unwrap();
        std::fs::write(&manager.config_file, json!({"oauthAccount":login.identity,"projects":{"test":"preferences"},"hasCompletedOnboarding":true}).to_string()).unwrap();
    }

    #[test]
    fn reauthentication_checks_identity_and_preserves_other_accounts() {
        for active in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let manager = manager(dir.path());
            let target = login("target", "org", "old");
            let ambient = if active {
                target.clone()
            } else {
                login("other", "org", "ambient")
            };
            manager.import(target.clone()).unwrap();
            activate(&manager, &ambient);
            let credentials_path = manager.config_dir.join(".credentials.json");
            let before_credentials = std::fs::read(&credentials_path).unwrap();
            let before_config = std::fs::read(&manager.config_file).unwrap();
            let before_store = std::fs::read(manager.root.join("accounts.json")).unwrap();
            let id = target.id().unwrap();
            assert!(
                manager
                    .reauthenticate(&id, login("wrong", "org", "new"))
                    .is_err()
            );
            assert_eq!(
                std::fs::read(manager.root.join("accounts.json")).unwrap(),
                before_store
            );
            assert_eq!(
                std::fs::read(&credentials_path).unwrap(),
                before_credentials
            );
            manager
                .reauthenticate(&id, login("target", "org", "new"))
                .unwrap();
            assert_eq!(manager.load().unwrap().accounts.len(), 1);
            assert_eq!(
                manager.usage_credentials(&id).unwrap().0["accessToken"],
                "new"
            );
            assert_eq!(std::fs::read(&manager.config_file).unwrap(), before_config);
            if active {
                assert_eq!(
                    read_object(&credentials_path).unwrap()["mcpOAuth"]["secret"],
                    "preserved"
                );
            } else {
                assert_eq!(
                    std::fs::read(&credentials_path).unwrap(),
                    before_credentials
                );
            }
        }
    }

    #[test]
    fn discovery_without_consent_never_opens_ambient_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("saved", "one", "stored")).unwrap();
        // Invalid identity metadata leaves activity unknown; never parse credentials.
        std::fs::write(manager.config_dir.join(".credentials.json"), "invalid JSON").unwrap();
        std::fs::write(&manager.config_file, "invalid JSON").unwrap();
        let list = manager.list_with_consent(false).unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].is_saved && !list[0].is_active);
        assert!(manager.list_with_consent(true).is_err());
    }

    #[test]
    fn unknown_activity_keeps_saved_accounts_switchable_after_logout() {
        let dir = tempfile::tempdir().unwrap();
        let account_manager = manager(dir.path());
        let saved = login("b", "two", "saved-token");
        account_manager.import(saved.clone()).unwrap();
        activate(&account_manager, &saved);
        assert!(account_manager.list_with_consent(true).unwrap()[0].is_active);
        assert!(!account_manager.list_with_consent(false).unwrap()[0].is_active);

        // Logout can preserve unrelated secrets and stale account metadata.
        let credential_path = account_manager.config_dir.join(".credentials.json");
        let unrelated = json!({"mcpOAuth":{"secret":"preserved"},"pluginSecrets":{"x":"secret"}});
        std::fs::write(&credential_path, unrelated.to_string()).unwrap();
        for consent in [false, true] {
            let accounts = account_manager.list_with_consent(consent).unwrap();
            assert_eq!(accounts.len(), 1);
            assert!(accounts[0].is_saved && !accounts[0].is_active);
        }
        account_manager.switch("b:two").unwrap();
        let restored = read_object(&credential_path).unwrap();
        assert_eq!(restored["claudeAiOauth"]["accessToken"], "saved-token");
        assert_eq!(restored["mcpOAuth"], unrelated["mcpOAuth"]);
        assert_eq!(restored["pluginSecrets"], unrelated["pluginSecrets"]);
        assert!(account_manager.list_with_consent(true).unwrap()[0].is_active);
        assert!(!account_manager.list_with_consent(false).unwrap()[0].is_active);
    }

    #[test]
    fn blank_token_logout_keeps_saved_accounts_listed_and_switchable() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "first")).unwrap();
        manager.import(login("b", "two", "second")).unwrap();
        // Signed out, but the OAuth entry and the identity metadata remain.
        let mut signed_out = login("b", "two", "");
        signed_out.oauth["refreshToken"] = json!("");
        activate(&manager, &signed_out);
        let credential_path = manager.config_dir.join(".credentials.json");

        for consent in [false, true] {
            let accounts = manager.list_with_consent(consent).unwrap();
            assert_eq!(accounts.len(), 2);
            assert!(accounts.iter().all(|a| a.is_saved && !a.is_active));
        }
        assert!(
            manager
                .save_current()
                .unwrap_err()
                .to_string()
                .contains("No Claude Code subscription login found")
        );

        manager.switch("a:one").unwrap();
        let restored = read_object(&credential_path).unwrap();
        assert_eq!(restored["claudeAiOauth"]["accessToken"], "first");
        assert_eq!(restored["mcpOAuth"]["secret"], "preserved");
        // The blank login was never saved over account b.
        assert_eq!(
            manager.usage_credentials("b:two").unwrap().0["accessToken"],
            "second"
        );
        assert!(
            manager
                .list_with_consent(true)
                .unwrap()
                .iter()
                .any(|a| a.id == "a:one" && a.is_active)
        );
    }

    #[test]
    fn blank_token_logout_with_corrupt_config_is_still_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "first")).unwrap();
        let mut signed_out = login("b", "two", "");
        signed_out.oauth["refreshToken"] = json!("");
        activate(&manager, &signed_out);
        std::fs::write(&manager.config_file, "invalid JSON").unwrap();
        let credential_path = manager.config_dir.join(".credentials.json");
        let before = std::fs::read(&credential_path).unwrap();

        assert!(manager.list_with_consent(true).is_err());
        assert!(manager.switch("a:one").is_err());
        assert_eq!(std::fs::read(&credential_path).unwrap(), before);
    }

    #[test]
    fn access_only_login_is_never_overwritten_by_a_switch() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "first")).unwrap();
        // Still usable until it expires, but it can't be saved without a refresh token.
        let mut access_only = login("b", "two", "live");
        access_only.oauth["refreshToken"] = json!("");
        activate(&manager, &access_only);
        let credential_path = manager.config_dir.join(".credentials.json");
        let before = std::fs::read(&credential_path).unwrap();

        assert!(manager.switch("a:one").is_err());
        assert_eq!(std::fs::read(&credential_path).unwrap(), before);
    }

    #[cfg(windows)]
    #[test]
    fn switching_does_not_require_a_metadata_write_after_credentials_change() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("b", "two", "new")).unwrap();
        let store_path = manager.root.join("accounts.json");
        let original_permissions = std::fs::metadata(&store_path).unwrap().permissions();
        let mut readonly = original_permissions.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&store_path, readonly).unwrap();
        let result = manager.switch("b:two");
        std::fs::set_permissions(&store_path, original_permissions).unwrap();
        result.unwrap();
        assert_eq!(
            read_login(&manager.config_dir, &manager.config_file)
                .unwrap()
                .unwrap()
                .id()
                .unwrap(),
            "b:two"
        );
    }

    #[test]
    fn switching_preserves_settings_and_latest_outgoing_refresh_token() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        let a = login("a", "org-a", "old");
        let b = login("b", "org-b", "second");
        manager.import(a).unwrap();
        manager.import(b.clone()).unwrap();
        activate(&manager, &login("a", "org-a", "rotated"));
        manager.switch(&b.id().unwrap()).unwrap();
        let credentials = read_object(&manager.config_dir.join(".credentials.json")).unwrap();
        assert_eq!(credentials["claudeAiOauth"]["accessToken"], "second");
        assert_eq!(credentials["mcpOAuth"]["secret"], "preserved");
        assert_eq!(credentials["pluginSecrets"]["x"], "secret");
        let config = read_object(&manager.config_file).unwrap();
        assert_eq!(config["oauthAccount"]["accountUuid"], "b");
        assert_eq!(config["projects"]["test"], "preferences");
        assert_eq!(config["hasCompletedOnboarding"], true);
        manager.switch("a:org-a").unwrap();
        assert_eq!(
            read_login(&manager.config_dir, &manager.config_file)
                .unwrap()
                .unwrap()
                .oauth["accessToken"],
            "rotated"
        );
    }

    #[test]
    fn first_switch_automatically_saves_ambient_account() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        activate(&manager, &login("a", "one", "ambient"));
        manager.import(login("b", "two", "new")).unwrap();
        assert!(
            manager
                .list_with_consent(true)
                .unwrap()
                .iter()
                .any(|a| a.is_active && !a.is_saved)
        );
        manager.switch("b:two").unwrap();
        manager.switch("a:one").unwrap();
        assert!(
            manager
                .list_with_consent(true)
                .unwrap()
                .iter()
                .any(|a| a.id == "a:one" && a.is_active && a.is_saved)
        );
    }

    #[test]
    fn same_email_and_different_organizations_remain_distinct() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "first")).unwrap();
        manager.import(login("a", "two", "second")).unwrap();
        manager.import(login("a", "one", "updated")).unwrap();
        assert_eq!(manager.list_with_consent(true).unwrap().len(), 2);
        assert_eq!(
            manager.load().unwrap().accounts[0].oauth["accessToken"],
            "updated"
        );
    }

    #[test]
    fn standalone_usage_account_is_the_single_saved_login_never_installed_in_claude_code() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        assert!(manager.standalone_usage_credentials().unwrap().is_none());

        manager.import(login("a", "one", "own-token")).unwrap();
        let (id, oauth) = manager.standalone_usage_credentials().unwrap().unwrap();
        assert_eq!(id, "a:one");
        assert_eq!(oauth["accessToken"], "own-token");

        // Two candidates: without Claude Code's consent nothing says which is meant.
        manager.import(login("b", "two", "other")).unwrap();
        assert!(manager.standalone_usage_credentials().unwrap().is_none());

        // Installing one into Claude Code shares its refresh chain; the other
        // account stays usable on its own.
        manager.switch("b:two").unwrap();
        assert_eq!(
            manager.standalone_usage_credentials().unwrap().unwrap().0,
            "a:one"
        );

        // A saved account that is the only one left but is shared is not offered.
        manager.remove("a:one").unwrap();
        assert!(manager.standalone_usage_credentials().unwrap().is_none());
    }

    #[test]
    fn standalone_credentials_snapshot_detects_only_changes_to_what_is_fetched() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager
            .import(login("a", "one", "standalone-secret"))
            .unwrap();
        let before = manager.standalone_usage_credentials_snapshot().unwrap();
        assert!(!format!("{before:?}").contains("standalone-secret"));

        // Saving a different shared Claude Code login leaves the standalone
        // account as the only candidate, so what the next fetch sends is unchanged.
        activate(&manager, &login("b", "two", "live-secret"));
        manager.save_current().unwrap();
        let after_save = manager.standalone_usage_credentials_snapshot().unwrap();
        assert_eq!(before, after_save);

        // Removing that unrelated account is also a no-op for the fetch.
        manager.remove("b:two").unwrap();
        let after_remove = manager.standalone_usage_credentials_snapshot().unwrap();
        assert_eq!(before, after_remove);

        // Removing the standalone account itself changes what is fetched.
        manager.remove("a:one").unwrap();
        assert_ne!(
            before,
            manager.standalone_usage_credentials_snapshot().unwrap()
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_switch_does_not_leave_the_target_isolated() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "isolated")).unwrap();
        activate(&manager, &login("c", "three", "live"));
        // The outgoing login is saved before the credentials change. A read-only
        // config directory makes that change fail after the save.
        let writable = std::fs::metadata(&manager.config_dir)
            .unwrap()
            .permissions();
        std::fs::set_permissions(&manager.config_dir, std::fs::Permissions::from_mode(0o500))
            .unwrap();
        let result = manager.switch("a:one");
        std::fs::set_permissions(&manager.config_dir, writable).unwrap();

        assert!(result.is_err());
        let store = manager.load().unwrap();
        assert!(!store.isolated_accounts.contains(&"a:one".to_string()));
        assert_eq!(store.installed_in_claude_code, None);
    }

    #[test]
    fn shared_login_marker_follows_save_current_import_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        activate(&manager, &login("a", "one", "live"));
        manager.save_current().unwrap();
        assert!(manager.standalone_usage_credentials().unwrap().is_none());

        // A fresh isolated sign-in of the same account is a new chain.
        manager.import(login("a", "one", "fresh-signin")).unwrap();
        let (_, oauth) = manager.standalone_usage_credentials().unwrap().unwrap();
        assert_eq!(oauth["accessToken"], "fresh-signin");

        manager.save_current().unwrap();
        manager.remove("a:one").unwrap();
        manager.import(login("a", "one", "again")).unwrap();
        assert!(manager.standalone_usage_credentials().unwrap().is_some());
    }

    #[test]
    fn store_without_shared_login_marker_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        std::fs::create_dir_all(&manager.root).unwrap();
        // Saved by a pre-marker build: provenance is unknown, so it may share
        // Claude Code's refresh chain and must not be used for standalone usage.
        let legacy = json!({"accounts": [{
            "oauth": login("a", "one", "t").oauth,
            "identity": login("a", "one", "t").identity,
        }]});
        secure_file::write_string(&manager.root.join("accounts.json"), &legacy.to_string())
            .unwrap();
        assert_eq!(manager.load().unwrap().accounts.len(), 1);
        assert!(manager.standalone_usage_credentials().unwrap().is_none());
        let summary = manager.saved_summary("a:one").unwrap();
        assert_eq!(summary.email, "same@example.com");
        assert!(manager.saved_summary("missing:acct").is_none());
        let accounts = manager.list_with_consent(false).unwrap();
        assert_eq!(accounts.len(), 1);
        assert!(accounts[0].is_saved);

        // Re-adding the account through a fresh isolated sign-in makes it eligible.
        manager.import(login("a", "one", "fresh")).unwrap();
        let (id, oauth) = manager.standalone_usage_credentials().unwrap().unwrap();
        assert_eq!(id, "a:one");
        assert_eq!(oauth["accessToken"], "fresh");
    }

    #[test]
    fn legacy_account_never_fills_the_standalone_slot() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        std::fs::create_dir_all(&manager.root).unwrap();
        let legacy = json!({"accounts": [{
            "oauth": login("a", "one", "t").oauth,
            "identity": login("a", "one", "t").identity,
        }]});
        secure_file::write_string(&manager.root.join("accounts.json"), &legacy.to_string())
            .unwrap();
        manager.import(login("b", "two", "fresh")).unwrap();
        // Two non-installed accounts: the single-candidate rule still applies.
        assert!(manager.standalone_usage_credentials().unwrap().is_none());
        manager.switch("b:two").unwrap();
        // Only the legacy account is left unassigned, and it has unknown provenance.
        assert!(manager.standalone_usage_credentials().unwrap().is_none());
    }

    #[test]
    fn import_marks_isolated_and_remove_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "fresh")).unwrap();
        assert_eq!(manager.load().unwrap().isolated_accounts, ["a:one"]);
        assert!(manager.standalone_usage_credentials().unwrap().is_some());

        manager.remove("a:one").unwrap();
        assert!(manager.load().unwrap().isolated_accounts.is_empty());
        assert!(manager.load().unwrap().accounts.is_empty());

        // Re-adding it from Claude Code's live login is a shared copy, not isolated.
        activate(&manager, &login("a", "one", "live"));
        manager.save_current().unwrap();
        assert!(manager.load().unwrap().isolated_accounts.is_empty());
        assert!(manager.standalone_usage_credentials().unwrap().is_none());
    }

    #[test]
    fn saving_claude_code_login_as_shared_copy_is_not_eligible() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "isolated")).unwrap();
        assert!(manager.standalone_usage_credentials().unwrap().is_some());

        // Copying Claude Code's live login overwrites the saved copy with the shared chain.
        activate(&manager, &login("a", "one", "live"));
        manager.save_current().unwrap();
        let store = manager.load().unwrap();
        assert_eq!(store.installed_in_claude_code.as_deref(), Some("a:one"));
        assert!(store.isolated_accounts.is_empty());
        assert!(manager.standalone_usage_credentials().unwrap().is_none());
        // Once it is no longer installed, it still lacks isolated provenance.
        manager.import(login("b", "two", "other")).unwrap();
        manager.switch("b:two").unwrap();
        assert!(manager.standalone_usage_credentials().unwrap().is_none());
    }

    #[test]
    fn import_into_records_login_and_marker_in_one_store() {
        let mut store = Store::default();
        import_into(&mut store, login("a", "one", "live"), true).unwrap();
        assert_eq!(store.accounts.len(), 1);
        assert_eq!(store.installed_in_claude_code.as_deref(), Some("a:one"));
        assert!(store.isolated_accounts.is_empty());

        // An invalid login fails before anything changes, so the store is never half-updated.
        let mut broken = login("b", "two", "t");
        broken.oauth = json!({"accessToken": "t"});
        assert!(import_into(&mut store, broken, true).is_err());
        assert_eq!(store.accounts.len(), 1);
        assert_eq!(store.installed_in_claude_code.as_deref(), Some("a:one"));
    }

    #[test]
    fn ambient_login_copied_on_switch_loses_isolated_provenance() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "isolated")).unwrap();
        // Claude Code holds a login for the same account that was not CodexBar's.
        activate(&manager, &login("a", "one", "ambient"));
        manager.import(login("b", "two", "new")).unwrap();
        manager.switch("b:two").unwrap();
        // The outgoing copy now carries Claude Code's chain, so it is not offered.
        // The account now installed in Claude Code is no longer isolated either.
        assert!(manager.load().unwrap().isolated_accounts.is_empty());
        assert!(manager.standalone_usage_credentials().unwrap().is_none());
    }

    #[test]
    fn standalone_skips_accounts_with_unreadable_identity() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        std::fs::create_dir_all(&manager.root).unwrap();
        let broken = json!({
            "oauth": login("x", "y", "broken").oauth,
            "identity": {"emailAddress": "same@example.com"},
        });
        let store = json!({
            "accounts": [broken, {
                "oauth": login("a", "one", "t").oauth,
                "identity": login("a", "one", "t").identity,
            }],
            "isolated_accounts": ["a:one"],
        });
        secure_file::write_string(&manager.root.join("accounts.json"), &store.to_string()).unwrap();
        let (id, oauth) = manager.standalone_usage_credentials().unwrap().unwrap();
        assert_eq!(id, "a:one");
        assert_eq!(oauth["accessToken"], "t");
    }

    #[test]
    fn token_refresh_updates_saved_account_without_creating_one() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "stale")).unwrap();
        let refreshed = login("a", "one", "rotated");
        manager
            .update_saved_oauth("a:one", &refreshed.oauth)
            .unwrap();
        assert_eq!(manager.load().unwrap().accounts.len(), 1);
        assert_eq!(
            manager.load().unwrap().accounts[0].oauth["accessToken"],
            "rotated"
        );
        assert_eq!(
            manager.load().unwrap().accounts[0].oauth["subscriptionType"],
            "max"
        );

        manager
            .update_saved_oauth("missing:account", &refreshed.oauth)
            .unwrap();
        assert_eq!(manager.load().unwrap().accounts.len(), 1);
    }

    #[test]
    fn metadata_bridge_never_contains_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        manager.import(login("a", "one", "secret-token")).unwrap();
        let json = serde_json::to_string(&manager.list_with_consent(true).unwrap()).unwrap();
        assert!(!json.contains("secret-token"));
        assert!(!json.contains("refreshToken"));
        assert!(json.contains("isSaved"));
        #[cfg(windows)]
        assert!(
            !std::fs::read_to_string(manager.root.join("accounts.json"))
                .unwrap()
                .contains("secret-token")
        );
    }

    #[test]
    fn corrupt_config_and_unknown_target_do_not_replace_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        activate(&manager, &login("a", "one", "original"));
        manager.import(login("b", "two", "other")).unwrap();
        let path = manager.config_dir.join(".credentials.json");
        let original = std::fs::read(&path).unwrap();
        assert!(manager.switch("unknown").is_err());
        std::fs::write(&manager.config_file, "invalid JSON").unwrap();
        assert!(manager.switch("b:two").is_err());
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn corrupt_store_is_not_replaced_and_removal_does_not_log_out() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        activate(&manager, &login("a", "one", "original"));
        manager.save_current().unwrap();
        manager.remove("a:one").unwrap();
        let list = manager.list_with_consent(true).unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].is_active && !list[0].is_saved);
        let path = manager.root.join("accounts.json");
        std::fs::write(&path, "broken").unwrap();
        assert!(manager.save_current().is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "broken");
    }

    /// Opt-in compatibility smoke test. Uses existing saved logins only inside
    /// a disposable CLI home and makes no model requests. Never switches the
    /// user's real CLI home or prints credentials/identity values.
    #[test]
    #[ignore = "requires native Claude Code and at least two saved subscription accounts"]
    fn installed_cli_recognizes_saved_accounts_in_isolated_home() {
        use std::process::{Command, Stdio};
        let source = AccountManager::new().unwrap().load().unwrap();
        assert!(
            source.accounts.len() >= 2,
            "Save two accounts before running this smoke test."
        );
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path());
        for account in &source.accounts {
            manager.import(account.clone()).unwrap();
        }
        for account in source.accounts.iter().take(2) {
            manager.switch(&account.id().unwrap()).unwrap();
            let mut command = Command::new(super::login::executable().unwrap());
            command
                .args(["auth", "status", "--json"])
                .env("CLAUDE_CONFIG_DIR", &manager.config_dir)
                .current_dir(&manager.config_dir)
                .stdin(Stdio::null());
            for key in [
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDECODE",
            ] {
                command.env_remove(key);
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }
            let output = command.output().unwrap();
            assert!(
                output.status.success(),
                "Claude auth status failed in isolated home."
            );
            let status: Value =
                serde_json::from_slice(&output.stdout).expect("Claude status must return JSON.");
            assert!(
                status["loggedIn"] == true,
                "Claude must recognize the selected subscription login."
            );
            assert!(
                status["email"] == account.identity["emailAddress"],
                "Claude must report the selected account's identity."
            );
        }
    }
}
