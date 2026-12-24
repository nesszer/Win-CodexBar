//! Token account commands and DTOs.
//!
//! Token values themselves are never exposed to the frontend; only masked
//! metadata flows through the bridge. Active-account selection is clamped
//! against the current list size before each response.

use codexbar::core::{
    ProviderAccountData, ProviderId, TokenAccount, TokenAccountStore, TokenAccountSupport,
};
use codexbar::providers::claude::cost_account;
use serde::Serialize;

/// Bridge-friendly token account support descriptor for a provider.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct TokenAccountSupportBridge {
    pub provider_id: String,
    pub display_name: String,
    pub title: String,
    pub subtitle: String,
    pub placeholder: String,
}

/// Bridge-friendly token account (token value is never exposed).
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct TokenAccountBridge {
    pub id: String,
    pub label: String,
    pub added_at: String,
    pub last_used: Option<String>,
    pub is_active: bool,
    /// Claude config directory whose history this account owns for local
    /// cost estimates.
    pub claude_config_directory: Option<String>,
    /// Whether that directory currently exists.
    pub claude_config_directory_available: bool,
}

/// Bridge-friendly provider token accounts snapshot.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ProviderTokenAccountsBridge {
    pub provider_id: String,
    pub support: TokenAccountSupportBridge,
    pub accounts: Vec<TokenAccountBridge>,
    pub active_index: usize,
}

fn format_token_account_date(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|dt: chrono::DateTime<chrono::Utc>| dt.format("%b %d, %Y").to_string())
        .unwrap_or_else(|| "Unknown".to_string())
}

fn build_provider_token_accounts(
    provider_id: ProviderId,
    support: &TokenAccountSupport,
    accounts: Vec<TokenAccount>,
    active_index: usize,
) -> ProviderTokenAccountsBridge {
    let settings = codexbar::settings::Settings::load();
    let support_bridge = TokenAccountSupportBridge {
        provider_id: provider_id.cli_name().to_string(),
        display_name: provider_id.display_name().to_string(),
        title: support.title.to_string(),
        subtitle: support.subtitle.to_string(),
        placeholder: support.placeholder.to_string(),
    };
    let account_bridges: Vec<TokenAccountBridge> = accounts
        .iter()
        .enumerate()
        .map(|(i, a)| TokenAccountBridge {
            id: a.id.to_string(),
            label: a.label.clone(),
            added_at: format_token_account_date(a.added_at),
            last_used: a.last_used.map(format_token_account_date),
            is_active: i == active_index && !settings.token_account_is_inactive(provider_id, a),
            claude_config_directory: a.claude_config_directory.clone(),
            claude_config_directory_available: a
                .claude_config_directory
                .as_deref()
                .is_some_and(cost_account::is_config_directory_available),
        })
        .collect();
    ProviderTokenAccountsBridge {
        provider_id: provider_id.cli_name().to_string(),
        support: support_bridge,
        accounts: account_bridges,
        active_index,
    }
}

/// List all providers that support token accounts.
#[tauri::command]
pub fn get_token_account_providers() -> Vec<TokenAccountSupportBridge> {
    ProviderId::all()
        .iter()
        .filter_map(|&id| {
            TokenAccountSupport::for_provider(id).map(|s| TokenAccountSupportBridge {
                provider_id: id.cli_name().to_string(),
                display_name: id.display_name().to_string(),
                title: s.title.to_string(),
                subtitle: s.subtitle.to_string(),
                placeholder: s.placeholder.to_string(),
            })
        })
        .collect()
}

/// Load token accounts for a single provider.
#[tauri::command]
pub fn get_token_accounts(provider_id: String) -> Result<ProviderTokenAccountsBridge, String> {
    let id = super::parse_provider_arg(&provider_id)?;
    let support = TokenAccountSupport::for_provider(id)
        .ok_or_else(|| format!("Provider {provider_id} does not support token accounts"))?;
    let store = TokenAccountStore::new();
    let data = store.load_provider(id).map_err(|e| e.to_string())?;
    let active = data.clamped_active_index();
    Ok(build_provider_token_accounts(
        id,
        &support,
        data.accounts,
        active,
    ))
}

/// Selecting an account that Automatic leaves inactive switches its cookie
/// source back to Manual. Returns whether the setting changed.
fn activate_saved_account(id: ProviderId, account: &TokenAccount) -> Result<bool, String> {
    let _write_guard = codexbar::settings::Settings::lock_writes();
    let mut settings = codexbar::settings::Settings::load();
    if !settings.activate_token_account(id, account) {
        return Ok(false);
    }
    settings.save().map_err(|e| e.to_string())?;
    Ok(true)
}

/// Save `account` as a new entry. The first account also becomes active, and if
/// `activate` then fails the entry is taken out again, so a retry can't add the
/// same account twice. Returns whether activating changed the settings.
fn save_new_account(
    store: &TokenAccountStore,
    id: ProviderId,
    data: &mut ProviderAccountData,
    account: TokenAccount,
    activate: impl FnOnce(&TokenAccount) -> Result<bool, String>,
) -> Result<bool, String> {
    let first = data.accounts.is_empty();
    data.add_account(account.clone());
    store.save_provider(id, data).map_err(|e| e.to_string())?;
    if !first {
        return Ok(false);
    }
    activate(&account).map_err(|error| {
        data.remove_account(account.id);
        match store.save_provider(id, data) {
            Ok(()) => error,
            Err(undo) => format!("{error}; the account stays saved: {undo}"),
        }
    })
}

/// Add a token account for a provider.
#[tauri::command]
pub fn add_token_account(
    app: tauri::AppHandle,
    provider_id: String,
    label: String,
    token: String,
) -> Result<ProviderTokenAccountsBridge, String> {
    let id = super::parse_provider_arg(&provider_id)?;
    let support = TokenAccountSupport::for_provider(id)
        .ok_or_else(|| format!("Provider {provider_id} does not support token accounts"))?;
    super::validate_single_line_secret(&token, "Token", super::MAX_COOKIE_HEADER_LEN)?;
    let label = super::sanitize_optional_label(Some(label))?
        .unwrap_or_else(|| id.display_name().to_string());
    let store = TokenAccountStore::new();
    let mut data = store.load_provider(id).map_err(|e| e.to_string())?;
    let before = active_credentials(&data);
    let account = TokenAccount::new(label, token.trim());
    let activated = save_new_account(&store, id, &mut data, account, |account| {
        activate_saved_account(id, account)
    })?;
    if activated || active_credentials(&data) != before {
        super::provider_refresh::credentials_changed(&app, id);
    }
    let active = data.clamped_active_index();
    Ok(build_provider_token_accounts(
        id,
        &support,
        data.accounts,
        active,
    ))
}

/// Remove a token account by UUID string.
#[tauri::command]
pub fn remove_token_account(
    app: tauri::AppHandle,
    provider_id: String,
    account_id: String,
) -> Result<ProviderTokenAccountsBridge, String> {
    let id = super::parse_provider_arg(&provider_id)?;
    let support = TokenAccountSupport::for_provider(id)
        .ok_or_else(|| format!("Provider {provider_id} does not support token accounts"))?;
    let uuid = uuid::Uuid::parse_str(&account_id).map_err(|e| e.to_string())?;
    let store = TokenAccountStore::new();
    let mut data = store.load_provider(id).map_err(|e| e.to_string())?;
    let before = mapped_cost_directory(id, &data);
    let active_before = active_credentials(&data);
    data.remove_account(uuid);
    store.save_provider(id, &data).map_err(|e| e.to_string())?;
    super::forget_token_account(&app, id, uuid);
    clear_costs_if_mapping_changed(id, before, &data);
    if active_credentials(&data) != active_before {
        super::provider_refresh::credentials_changed(&app, id);
    }
    let active = data.clamped_active_index();
    Ok(build_provider_token_accounts(
        id,
        &support,
        data.accounts,
        active,
    ))
}

/// Set the active token account for a provider by UUID string.
#[tauri::command]
pub fn set_active_token_account(
    app: tauri::AppHandle,
    provider_id: String,
    account_id: String,
) -> Result<ProviderTokenAccountsBridge, String> {
    let id = super::parse_provider_arg(&provider_id)?;
    let support = TokenAccountSupport::for_provider(id)
        .ok_or_else(|| format!("Provider {provider_id} does not support token accounts"))?;
    let uuid = uuid::Uuid::parse_str(&account_id).map_err(|e| e.to_string())?;
    let store = TokenAccountStore::new();
    let mut data = store.load_provider(id).map_err(|e| e.to_string())?;
    let before = mapped_cost_directory(id, &data);
    let active_before = active_credentials(&data);
    let found = data.set_active_by_id(uuid);
    store.save_provider(id, &data).map_err(|e| e.to_string())?;
    clear_costs_if_mapping_changed(id, before, &data);
    // An account removed meanwhile must not switch the cookie source for another one.
    let activated = match data.active_account().filter(|_| found) {
        Some(account) => activate_saved_account(id, account)?,
        None => false,
    };
    if activated || active_credentials(&data) != active_before {
        super::provider_refresh::credentials_changed(&app, id);
    }
    let active = data.clamped_active_index();
    Ok(build_provider_token_accounts(
        id,
        &support,
        data.accounts,
        active,
    ))
}

/// Edit a saved token account in place. `label` replaces the saved label
/// unless it is blank. `token` replaces the saved credential only when it is
/// non-blank; a blank or missing value keeps the stored secret, which never
/// leaves the shell. Account id, timestamps, metadata and the active
/// selection are preserved.
#[tauri::command]
pub fn update_token_account(
    app: tauri::AppHandle,
    provider_id: String,
    account_id: String,
    label: String,
    token: Option<String>,
) -> Result<ProviderTokenAccountsBridge, String> {
    let id = super::parse_provider_arg(&provider_id)?;
    let support = TokenAccountSupport::for_provider(id)
        .ok_or_else(|| format!("Provider {provider_id} does not support token accounts"))?;
    let uuid = uuid::Uuid::parse_str(&account_id).map_err(|e| e.to_string())?;
    let label = super::sanitize_optional_label(Some(label))?;
    let token = token
        .map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty());
    if let Some(token) = token.as_deref() {
        super::validate_single_line_secret(token, "Token", super::MAX_COOKIE_HEADER_LEN)?;
    }
    let store = TokenAccountStore::new();
    let mut data = store.load_provider(id).map_err(|e| e.to_string())?;
    // Only a replaced credential on the active account changes what the next
    // fetch sends, so only that case drops auto-resume and freshness state.
    let active_before = active_credentials(&data);
    data.update_account(uuid, label.as_deref(), token.as_deref())
        .map_err(|e| e.to_string())?;
    store.save_provider(id, &data).map_err(|e| e.to_string())?;
    if active_credentials(&data) != active_before {
        super::provider_refresh::credentials_changed(&app, id);
    }
    let active = data.clamped_active_index();
    Ok(build_provider_token_accounts(
        id,
        &support,
        data.accounts,
        active,
    ))
}

/// Move a saved token account to `index` in the displayed list. The active
/// account is unchanged; it is re-resolved by id after the move.
#[tauri::command]
pub fn move_token_account(
    provider_id: String,
    account_id: String,
    index: usize,
) -> Result<ProviderTokenAccountsBridge, String> {
    let id = super::parse_provider_arg(&provider_id)?;
    let support = TokenAccountSupport::for_provider(id)
        .ok_or_else(|| format!("Provider {provider_id} does not support token accounts"))?;
    let uuid = uuid::Uuid::parse_str(&account_id).map_err(|e| e.to_string())?;
    let store = TokenAccountStore::new();
    let mut data = store.load_provider(id).map_err(|e| e.to_string())?;
    data.move_account(uuid, index).map_err(|e| e.to_string())?;
    store.save_provider(id, &data).map_err(|e| e.to_string())?;
    let active = data.clamped_active_index();
    Ok(build_provider_token_accounts(
        id,
        &support,
        data.accounts,
        active,
    ))
}

/// The active account's `(id, token)`: the credential the next fetch sends.
fn active_credentials(data: &ProviderAccountData) -> Option<(uuid::Uuid, String)> {
    data.active_account()
        .map(|account| (account.id, account.token.clone()))
}

/// Claude local cost estimates follow the active account's mapped config
/// directory; other providers have no such mapping.
fn mapped_cost_directory(id: ProviderId, data: &ProviderAccountData) -> Option<std::path::PathBuf> {
    (id == ProviderId::Claude)
        .then(|| cost_account::mapped_config_directory(data))
        .flatten()
}

/// Drop memoized local cost summaries when the scanned Claude history changes.
fn clear_costs_if_mapping_changed(
    id: ProviderId,
    before: Option<std::path::PathBuf>,
    after: &ProviderAccountData,
) {
    if before != mapped_cost_directory(id, after) {
        crate::commands::clear_provider_local_usage_cache();
    }
}

/// Map a Claude token account to the Claude config directory whose
/// projects history its local cost estimates scan. None or a blank value
/// clears the mapping and restores the combined history.
#[tauri::command]
pub fn set_token_account_claude_config_dir(
    provider_id: String,
    account_id: String,
    directory: Option<String>,
) -> Result<ProviderTokenAccountsBridge, String> {
    let id = super::parse_provider_arg(&provider_id)?;
    if id != ProviderId::Claude {
        return Err(format!(
            "Provider {provider_id} does not support a Claude config directory"
        ));
    }
    let support = TokenAccountSupport::for_provider(id)
        .ok_or_else(|| format!("Provider {provider_id} does not support token accounts"))?;
    let uuid = uuid::Uuid::parse_str(&account_id).map_err(|e| e.to_string())?;
    let directory = cost_account::normalize_config_directory(directory.as_deref())?;
    let store = TokenAccountStore::new();
    let mut data = store.load_provider(id).map_err(|e| e.to_string())?;
    let before = mapped_cost_directory(id, &data);
    let account = data
        .accounts
        .iter_mut()
        .find(|account| account.id == uuid)
        .ok_or_else(|| "Token account not found".to_string())?;
    account.claude_config_directory = directory;
    store.save_provider(id, &data).map_err(|e| e.to_string())?;
    clear_costs_if_mapping_changed(id, before, &data);
    let active = data.clamped_active_index();
    Ok(build_provider_token_accounts(
        id,
        &support,
        data.accounts,
        active,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_account_that_cannot_be_activated_is_not_kept() {
        let dir = std::env::temp_dir().join(format!("codexbar-tokens-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let store = TokenAccountStore::with_path(dir.join("token-accounts.json"));
        let id = ProviderId::Kimi;
        let saved = |store: &TokenAccountStore| store.load_provider(id).unwrap().accounts.len();
        let account = || TokenAccount::new("Work", "kimi-auth=fixture");
        let mut data = store.load_provider(id).unwrap();

        let error = save_new_account(&store, id, &mut data, account(), |_| {
            Err("settings are read-only".to_string())
        });
        assert_eq!(error, Err("settings are read-only".to_string()));
        assert_eq!(saved(&store), 0);

        let retried = save_new_account(&store, id, &mut data, account(), |_| Ok(true));
        assert_eq!(retried, Ok(true));
        assert_eq!(saved(&store), 1);

        // Later accounts don't become active, so nothing is activated.
        let second = save_new_account(&store, id, &mut data, account(), |_| {
            panic!("only the first account is activated")
        });
        assert_eq!(second, Ok(false));
        assert_eq!(saved(&store), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_a_change_to_the_active_account_credentials_counts() {
        let mut data = ProviderAccountData::new();
        data.add_account(TokenAccount::new("first", "token-a"));
        let first = data.accounts[0].id;
        let initial = active_credentials(&data);

        // Adding a second account that does not become active is a no-op.
        data.add_account(TokenAccount::new("second", "token-b"));
        let second = data.accounts[1].id;
        assert_eq!(active_credentials(&data), initial);

        // Removing a non-active account is a no-op.
        data.remove_account(second);
        assert_eq!(active_credentials(&data), initial);

        // Re-selecting the active account is a no-op.
        data.set_active_by_id(first);
        assert_eq!(active_credentials(&data), initial);

        // Saving the same token again, even with a new label, is a no-op.
        data.update_account(first, Some("renamed"), Some("token-a"))
            .unwrap();
        assert_eq!(active_credentials(&data), initial);

        // Changing the active token acts.
        data.update_account(first, None, Some("token-c")).unwrap();
        assert_ne!(active_credentials(&data), initial);

        // Switching active accounts acts.
        data.add_account(TokenAccount::new("third", "token-d"));
        let third = data.accounts[1].id;
        let before_switch = active_credentials(&data);
        data.set_active_by_id(third);
        assert_ne!(active_credentials(&data), before_switch);
    }
}
