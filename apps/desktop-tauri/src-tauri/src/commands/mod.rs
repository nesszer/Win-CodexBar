use std::collections::HashSet;
use std::sync::Mutex;

use codexbar::core::{
    FetchContext, ManualEmptyCookiePolicy, ProviderAccountData, ProviderFetchResult, ProviderId,
    ProviderMetadata, RateWindow, SourceMode, TokenAccountStore,
};
use codexbar::locale;
use codexbar::login::{self, LoginOutcome};
use codexbar::providers::copilot::login::{finish_device_login, start_device_login};
use codexbar::providers::copilot::{CopilotApi, device_flow::CopilotDeviceFlow};
use codexbar::providers::instantiate_provider;
use codexbar::secure_file::{self, SecureFileStatus};
use codexbar::settings::{
    ApiKeys, Language, ManualCookies, MetricPreference, Settings, ThemePreference, TrayIconMode,
    UpdateChannel,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tauri::{Emitter, Manager};

use crate::events;
use crate::state::AppState;
use crate::surface::SurfaceMode;
use crate::surface_target::SurfaceTarget;

mod chart;
mod currency;
mod spend_contract;
mod tokens;
mod updater;
mod usage_spend;

mod agent_sessions;
mod bridge;
mod browser_import;
mod claude_accounts;
pub(crate) mod claude_reconciliation;
mod claude_swap_usage;
mod claude_usage;
mod codex_accounts;
mod codex_workspaces;
mod cookie_signin;
mod credential_alerts;
mod credential_detection;
mod credentials;
mod diagnostics;
mod grok_accounts;
mod hooks;
mod locale_cmd;
mod openai_live;
mod ordered_save;
mod preferences_transfer;
mod provider_account_usage;
mod provider_detail;
mod provider_refresh;
mod provider_settings;
mod providers;
mod settings;
mod shortcuts;
mod surface;
mod system;
mod usage_items;
mod warning_identity;

pub use agent_sessions::*;
pub(crate) use bridge::*;
pub use browser_import::*;
pub use claude_accounts::*;
pub use claude_swap_usage::*;
pub use claude_usage::*;
pub use codex_accounts::*;
pub use codex_workspaces::*;
pub use cookie_signin::*;
pub use credential_detection::*;
pub use credentials::*;
pub use diagnostics::*;
pub use grok_accounts::*;
pub use hooks::*;
pub use locale_cmd::*;
pub use openai_live::*;
pub use preferences_transfer::*;
pub use provider_account_usage::*;
pub use provider_detail::*;
pub(crate) use provider_refresh::credentials_are_current;
#[cfg(test)]
pub(crate) use provider_refresh::is_provider_cache_fresh;
pub(crate) use provider_refresh::{ProviderRefreshOutcome, ProviderRefreshSkipReason};
pub use provider_settings::*;
pub use providers::*;
pub use settings::*;
pub use shortcuts::*;
pub use surface::*;
pub use system::*;
pub(crate) use usage_items::*;

#[cfg(test)]
mod credential_lane_tests;
#[cfg(test)]
mod fetch_context_tests;
#[cfg(test)]
mod last_good_owner_tests;
#[cfg(test)]
mod openai_live_tests;
#[cfg(test)]
mod providers_wire_shape_tests;
#[cfg(test)]
mod session_cookie_scope_tests;
#[cfg(test)]
mod settings_wire_shape_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod token_account_source_tests;

pub use chart::*;
pub use currency::*;
pub use spend_contract::*;
pub use tokens::*;
pub use updater::*;
pub use usage_spend::*;

const PROVIDER_CACHE_STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_API_KEY_LEN: usize = 16 * 1024;
const MAX_COOKIE_HEADER_LEN: usize = 64 * 1024;
const MAX_LABEL_LEN: usize = 80;

fn parse_provider_arg(provider_id: &str) -> Result<ProviderId, String> {
    let trimmed = provider_id.trim();
    if trimmed.is_empty() {
        return Err("Provider id is empty".to_string());
    }
    if trimmed.len() > 64 || trimmed.chars().any(char::is_control) {
        return Err("Provider id is invalid".to_string());
    }
    ProviderId::from_cli_name(trimmed).ok_or_else(|| format!("Unknown provider: {trimmed}"))
}

fn canonical_provider_arg(provider_id: &str) -> Result<String, String> {
    Ok(parse_provider_arg(provider_id)?.cli_name().to_string())
}

/// `login_method` is the cached snapshot's plan label; providers whose
/// dashboard depends on the account plan use it (for example Claude, upstream
/// #4503). Pass `None` when no snapshot is cached.
fn provider_dashboard_url(
    id: ProviderId,
    settings: &Settings,
    login_method: Option<&str>,
) -> Option<String> {
    match id {
        ProviderId::MiniMax => Some(
            codexbar::providers::MiniMaxProvider::dashboard_url_for_region(Some(
                settings.api_region(id),
            )),
        ),
        ProviderId::Kimi => Some(
            codexbar::providers::KimiRegion::from_settings(Some(settings.api_region(id)))
                .console_url()
                .to_string(),
        ),
        // The llmman dashboard is the configured daemon itself.
        ProviderId::LLMMan => Some(codexbar::providers::llmman::dashboard_url(Some(
            settings.workspace_id(id),
        ))),
        _ => {
            let provider = instantiate_provider(id);
            provider
                .dashboard_url_for_region(settings.api_region(id))
                .or_else(|| {
                    provider
                        .dashboard_url_for_login_method(login_method)
                        .map(str::to_string)
                })
        }
    }
}

fn validate_single_line_secret(value: &str, field: &str, max_len: usize) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{field} is empty"));
    }
    if trimmed.len() > max_len {
        return Err(format!("{field} is too long"));
    }
    if trimmed.contains('\r') || trimmed.contains('\n') {
        return Err(format!("{field} must be a single line"));
    }
    Ok(())
}

fn sanitize_optional_label(label: Option<String>) -> Result<Option<String>, String> {
    let Some(label) = label else {
        return Ok(None);
    };
    let trimmed = label.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > MAX_LABEL_LEN || trimmed.chars().any(char::is_control) {
        return Err("Label is invalid".to_string());
    }
    Ok(Some(trimmed.to_string()))
}
