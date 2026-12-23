use super::*;

// ── Credential store commands ─────────────────────────────────────────

/// Bridge-friendly API key info (secrets masked).
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyInfoBridge {
    pub provider_id: String,
    pub provider: String,
    pub masked_key: String,
    pub saved_at: String,
    pub label: Option<String>,
}

/// Bridge-friendly saved cookie info.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct CookieInfoBridge {
    pub provider_id: String,
    pub provider: String,
    pub saved_at: String,
}

/// Bridge-friendly provider config info for the API keys tab.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ApiKeyProviderInfoBridge {
    pub id: String,
    pub display_name: String,
    pub env_var: Option<String>,
    pub help: Option<String>,
    pub dashboard_url: Option<String>,
}

/// App metadata for the About tab.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct AppInfoBridge {
    pub name: String,
    pub version: String,
    pub build_number: String,
    /// UTC date this binary was built (YYYY-MM-DD). `None` when the build
    /// script output was reused from a target dir shared with another branch.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub build_date: Option<String>,
    pub update_channel: String,
    pub tagline: String,
}

#[tauri::command]
pub fn get_api_keys() -> Vec<ApiKeyInfoBridge> {
    let keys = ApiKeys::load();
    keys.get_all_for_display()
        .into_iter()
        .map(|info| ApiKeyInfoBridge {
            provider_id: info.provider_id,
            provider: info.provider,
            masked_key: info.masked_key,
            saved_at: info.saved_at,
            label: info.label,
        })
        .collect()
}

#[tauri::command]
pub fn get_api_key_providers() -> Vec<ApiKeyProviderInfoBridge> {
    codexbar::settings::get_api_key_providers()
        .into_iter()
        .map(|p| ApiKeyProviderInfoBridge {
            id: p.id.cli_name().to_string(),
            display_name: p.name.to_string(),
            env_var: p.api_key_env_var.map(|s| s.to_string()),
            help: p.api_key_help.map(|s| s.to_string()),
            dashboard_url: p.dashboard_url.map(|s| s.to_string()),
        })
        .collect()
}

#[tauri::command]
pub fn set_api_key(
    app: tauri::AppHandle,
    provider_id: String,
    api_key: String,
    label: Option<String>,
) -> Result<Vec<ApiKeyInfoBridge>, String> {
    let (canonical_provider, changed) = write_api_key(&provider_id, &api_key, label)?;
    if changed && let Ok(id) = parse_provider_arg(&canonical_provider) {
        super::provider_refresh::credentials_changed(&app, id);
    }
    events::emit_api_keys_updated(&app, &canonical_provider);
    Ok(get_api_keys())
}

fn store_api_key(
    keys: &mut ApiKeys,
    canonical_provider: &str,
    api_key: &str,
    label: Option<&str>,
) -> bool {
    let before = keys.get(canonical_provider).map(str::to_owned);
    keys.set(canonical_provider, api_key, label);
    before.as_deref() != keys.get(canonical_provider)
}

fn remove_stored_key(keys: &mut ApiKeys, canonical_provider: &str) -> bool {
    let before = keys.get(canonical_provider).map(str::to_owned);
    keys.remove(canonical_provider);
    before.as_deref() != keys.get(canonical_provider)
}

/// Validates and persists one provider's API key, returning the canonical
/// provider id and whether the stored key value changed. Emission is left to
/// the command so this stays testable without an `AppHandle`.
pub(super) fn write_api_key(
    provider_id: &str,
    api_key: &str,
    label: Option<String>,
) -> Result<(String, bool), String> {
    let canonical_provider = canonical_provider_arg(provider_id)?;
    if !codexbar::settings::get_api_key_providers()
        .iter()
        .any(|p| p.id.cli_name() == canonical_provider)
    {
        return Err(format!(
            "Provider '{canonical_provider}' does not support API-key storage"
        ));
    }
    validate_single_line_secret(api_key, "API key", MAX_API_KEY_LEN)?;
    let label = sanitize_optional_label(label)?;

    let mut keys = ApiKeys::load();
    let changed = store_api_key(
        &mut keys,
        &canonical_provider,
        api_key.trim(),
        label.as_deref(),
    );
    keys.save().map_err(|e| e.to_string())?;
    Ok((canonical_provider, changed))
}

#[tauri::command]
pub fn remove_api_key(
    app: tauri::AppHandle,
    provider_id: String,
) -> Result<Vec<ApiKeyInfoBridge>, String> {
    let (canonical_provider, changed) = remove_stored_api_key(&provider_id)?;
    if changed && let Ok(id) = parse_provider_arg(&canonical_provider) {
        super::provider_refresh::credentials_changed(&app, id);
    }
    events::emit_api_keys_updated(&app, &canonical_provider);
    Ok(get_api_keys())
}

/// Removes one provider's stored API key, returning the canonical provider id
/// and whether a stored key value was removed.
pub(super) fn remove_stored_api_key(provider_id: &str) -> Result<(String, bool), String> {
    let canonical_provider = canonical_provider_arg(provider_id)?;
    let mut keys = ApiKeys::load();
    let changed = remove_stored_key(&mut keys, &canonical_provider);
    keys.save().map_err(|e| e.to_string())?;
    Ok((canonical_provider, changed))
}

#[tauri::command]
pub fn get_manual_cookies() -> Vec<CookieInfoBridge> {
    let cookies = ManualCookies::load();
    cookies
        .get_all_for_display()
        .into_iter()
        .map(|info| CookieInfoBridge {
            provider_id: info.provider_id,
            provider: info.provider,
            saved_at: info.saved_at,
        })
        .collect()
}

#[tauri::command]
pub fn set_manual_cookie(
    app: tauri::AppHandle,
    provider_id: String,
    cookie_header: String,
) -> Result<Vec<CookieInfoBridge>, String> {
    let (id, changed) = write_manual_cookie(&provider_id, &cookie_header)?;
    if changed {
        super::provider_refresh::credentials_changed(&app, id);
    }
    Ok(get_manual_cookies())
}

/// Store a manual cookie and return whether the stored header value changed.
pub(super) fn store_manual_cookie(
    cookies: &mut ManualCookies,
    provider_id: &str,
    cookie_header: &str,
) -> bool {
    let before = cookies.get(provider_id).map(str::to_owned);
    cookies.set(provider_id, cookie_header);
    before.as_deref() != cookies.get(provider_id)
}

fn remove_stored_cookie(cookies: &mut ManualCookies, provider_id: &str) -> bool {
    let before = cookies.get(provider_id).map(str::to_owned);
    cookies.remove(provider_id);
    before.as_deref() != cookies.get(provider_id)
}

/// Validates and persists one provider's manual cookie header, returning its
/// id and whether the stored cookie value changed. Kept apart from the command
/// so it is testable without an `AppHandle`.
pub(super) fn write_manual_cookie(
    provider_id: &str,
    cookie_header: &str,
) -> Result<(ProviderId, bool), String> {
    let id = parse_provider_arg(provider_id)?;
    if id.cookie_domain().is_none() {
        return Err(format!(
            "Provider '{}' does not support manual cookie storage",
            id.cli_name()
        ));
    }
    validate_single_line_secret(cookie_header, "Cookie header", MAX_COOKIE_HEADER_LEN)?;

    let mut cookies = ManualCookies::load();
    let changed = store_manual_cookie(&mut cookies, id.cli_name(), cookie_header.trim());
    cookies.save().map_err(|e| e.to_string())?;
    Ok((id, changed))
}

#[tauri::command]
pub fn remove_manual_cookie(
    app: tauri::AppHandle,
    provider_id: String,
) -> Result<Vec<CookieInfoBridge>, String> {
    let (canonical_provider, changed) = remove_stored_manual_cookie(&provider_id)?;
    if changed && let Ok(id) = parse_provider_arg(&canonical_provider) {
        super::provider_refresh::credentials_changed(&app, id);
    }
    Ok(get_manual_cookies())
}

/// Removes one provider's manual cookie, returning the canonical provider id
/// and whether a stored cookie value was removed.
pub(super) fn remove_stored_manual_cookie(provider_id: &str) -> Result<(String, bool), String> {
    let canonical_provider = canonical_provider_arg(provider_id)?;
    let mut cookies = ManualCookies::load();
    let changed = remove_stored_cookie(&mut cookies, &canonical_provider);
    cookies.save().map_err(|e| e.to_string())?;
    Ok((canonical_provider, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storing_or_removing_the_same_credential_is_a_noop() {
        let mut keys = ApiKeys::default();
        assert!(store_api_key(
            &mut keys,
            "openrouter",
            "sk-test",
            Some("Work")
        ));
        // A label-only change keeps the stored key value.
        assert!(!store_api_key(
            &mut keys,
            "openrouter",
            "sk-test",
            Some("Other")
        ));
        assert!(store_api_key(&mut keys, "openrouter", "sk-other", None));
        assert!(remove_stored_key(&mut keys, "openrouter"));
        assert!(!remove_stored_key(&mut keys, "openrouter"));

        let mut cookies = ManualCookies::default();
        assert!(store_manual_cookie(&mut cookies, "codex", "session=a"));
        assert!(!store_manual_cookie(&mut cookies, "codex", "session=a"));
        assert!(store_manual_cookie(&mut cookies, "codex", "session=b"));
        assert!(remove_stored_cookie(&mut cookies, "codex"));
        assert!(!remove_stored_cookie(&mut cookies, "codex"));
    }
}
