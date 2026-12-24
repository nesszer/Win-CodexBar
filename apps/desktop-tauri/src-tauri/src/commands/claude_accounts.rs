use super::claude_swap_usage::{
    PoolObservation, begin_pool_read, observe_list, record_observation,
};
use super::{claude_reconciliation, invalidate_account_usage};
use crate::state::AppState;
use codexbar::core::ProviderId;
use codexbar::providers::claude::accounts::{self, AccountManager, ClaudeAccount};
use codexbar::providers::claude::claude_swap::{
    self, ClaudeSwapAccount, ClaudeSwapAccountAction, ClaudeSwapAccountList, ClaudeSwapAccountRow,
    ClaudeSwapAccountSource, ClaudeSwapUsageStatus,
};
use serde::Serialize;
use std::sync::Mutex;
use std::time::Duration;
use tauri::Emitter;
use tauri::Manager;

static MUTATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const AMBIENT_RECONCILIATION_GRACE: Duration = Duration::from_secs(5);

pub fn claude_accounts_list() -> Result<Vec<ClaudeAccount>, String> {
    AccountManager::new()
        .and_then(|m| m.list())
        .map_err(|e| e.to_string())
}

/// External claude-swap accounts plus adapter status for the settings UI.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapAccountsState {
    pub enabled: bool,
    pub source: ClaudeSwapAccountSource,
    pub executable_configured: bool,
    pub accounts: Vec<ClaudeSwapAccount>,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
struct ClaudeSwapConfig {
    enabled: bool,
    executable_path: String,
    source: ClaudeSwapAccountSource,
    hide_personal_info: bool,
    weekly_progress_work_days: Option<u8>,
}

impl ClaudeSwapConfig {
    fn load() -> Self {
        let settings = codexbar::settings::Settings::load();
        Self {
            enabled: settings.claude_swap_enabled(),
            executable_path: settings.claude_swap_executable_path().to_string(),
            source: settings.claude_swap_source(),
            hide_personal_info: settings.hide_personal_info,
            weekly_progress_work_days: settings.weekly_progress_work_days,
        }
    }

    fn require_enabled() -> Result<Self, String> {
        let config = Self::load();
        if !config.enabled {
            return Err("claude-swap integration is disabled.".to_string());
        }
        if config.executable_path.trim().is_empty() {
            return Err(format!(
                "No {} executable path is configured.",
                config.source.label()
            ));
        }
        Ok(config)
    }
}

/// Read the pool for the settings list. Also returns what the read saw, for the
/// Overview usage cache: `Inactive` when no pool can be read, and `None` when
/// the read failed, so the last good cache is kept.
fn claude_swap_accounts_state() -> (ClaudeSwapAccountsState, Option<PoolObservation>) {
    let config = ClaudeSwapConfig::load();
    let enabled = config.enabled;
    let executable_configured = !config.executable_path.trim().is_empty();
    if !enabled || !executable_configured {
        return (
            ClaudeSwapAccountsState {
                enabled,
                source: config.source,
                executable_configured,
                accounts: Vec::new(),
                error: None,
            },
            Some(PoolObservation::Inactive),
        );
    }
    match claude_swap::read_account_list(&config.executable_path, config.source) {
        Ok(list) => {
            let observation = observe_list(&list, config.source);
            let now = chrono::Utc::now();
            let mut accounts =
                claude_swap::project_accounts(&list, config.source, config.hide_personal_info);
            claude_swap::expire_stale_usage(&mut accounts, now);
            claude_swap::attach_session_forecasts(&list, &mut accounts, now, |sample| {
                claude_swap::record_and_forecast(sample, now, config.weekly_progress_work_days)
            });
            (
                ClaudeSwapAccountsState {
                    enabled,
                    source: config.source,
                    executable_configured,
                    accounts,
                    error: None,
                },
                Some(observation),
            )
        }
        // Adapter failures are isolated from ambient Claude usage: the last
        // built-in account list still renders and the error is surfaced inline.
        Err(error) => (
            ClaudeSwapAccountsState {
                enabled,
                source: config.source,
                executable_configured,
                accounts: Vec::new(),
                error: Some(error.to_string()),
            },
            None,
        ),
    }
}

fn account_row_for_slot(
    list: &ClaudeSwapAccountList,
    slot: u32,
) -> Result<&ClaudeSwapAccountRow, String> {
    list.accounts
        .iter()
        .find(|account| account.number == slot)
        .ok_or_else(|| "claude-swap did not report that account slot.".to_string())
}

fn grace_outcome(
    completed: Option<claude_reconciliation::ClaudeReconciliationSnapshot>,
    pending: &claude_reconciliation::ClaudeReconciliationSnapshot,
) -> claude_reconciliation::ClaudeReconciliationSnapshot {
    completed.unwrap_or_else(|| pending.clone())
}

/// Start a generation-owned provider refresh and return its authoritative
/// snapshot. A slow refresh returns `pending`; its detached worker later
/// updates application state and emits one best-effort state-change event.
async fn refresh_after_claude_change(
    app: tauri::AppHandle,
) -> Result<claude_reconciliation::ClaudeReconciliationSnapshot, String> {
    let settings = codexbar::settings::Settings::load();
    let (reconciliation, reconciliation_pending) = {
        let state = app.state::<Mutex<AppState>>();
        let mut state = state.lock().map_err(|e| e.to_string())?;
        let usage_pending = invalidate_account_usage(&mut state, ProviderId::Claude);
        crate::events::emit_provider_updated(&app, &usage_pending, &settings);
        state.claude_reconciliation.begin()
    };
    claude_reconciliation::emit(&app, &reconciliation_pending);
    let refresh_app = app.clone();
    let mut ambient = tauri::async_runtime::spawn(async move {
        let result = claude_reconciliation::ClaudeReconciliationResult::from_refresh(
            super::do_refresh_providers_with_outcome(&refresh_app).await,
        );
        let (is_current, snapshot) = {
            let state = refresh_app.state::<Mutex<AppState>>();
            let mut state = state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.claude_reconciliation.complete(reconciliation, result)
        };
        if is_current {
            claude_reconciliation::emit(&refresh_app, &snapshot);
            changed(&refresh_app);
        } else {
            tracing::debug!(
                generation = snapshot.generation,
                detail = %snapshot.detail,
                "Claude reconciliation completed after a newer generation"
            );
        }
        snapshot
    });
    match tokio::time::timeout(AMBIENT_RECONCILIATION_GRACE, &mut ambient).await {
        Ok(joined) => joined.map_err(|error| error.to_string()),
        Err(_) => Ok(grace_outcome(None, &reconciliation_pending)),
    }
}

#[tauri::command]
pub fn claude_reconciliation_state(
    state: tauri::State<'_, Mutex<AppState>>,
) -> Result<Option<claude_reconciliation::ClaudeReconciliationSnapshot>, String> {
    let state = state.lock().map_err(|error| error.to_string())?;
    Ok(state.claude_reconciliation.snapshot())
}

#[derive(Debug, Clone, Copy)]
enum ClaudeSwapAccountOperation {
    Switch,
    Reauthenticate,
}

#[derive(Debug, PartialEq, Eq)]
struct ClaudeSwapMutationOutcome {
    applied: bool,
    error: Option<String>,
}

impl ClaudeSwapMutationOutcome {
    fn confirmed() -> Self {
        Self {
            applied: true,
            error: None,
        }
    }

    fn applied_unconfirmed(error: impl Into<String>) -> Self {
        Self {
            applied: true,
            error: Some(error.into()),
        }
    }
}

fn validate_claude_swap_operation(
    operation: ClaudeSwapAccountOperation,
    source: ClaudeSwapAccountSource,
    list: &ClaudeSwapAccountList,
    account: &ClaudeSwapAccountRow,
) -> Result<(), String> {
    let expected_action = match operation {
        ClaudeSwapAccountOperation::Switch => ClaudeSwapAccountAction::Switch,
        ClaudeSwapAccountOperation::Reauthenticate => ClaudeSwapAccountAction::Reauthenticate,
    };
    if claude_swap::action_for_account(list, account, source) == Some(expected_action) {
        return Ok(());
    }
    if !source.supports_switching() {
        return Err(format!(
            "{} picks the account for each request; CodexBar does not switch its accounts.",
            source.label()
        ));
    }
    if !list.supports_account_switching {
        return Err(
            "This claude-swap adapter is read-only and does not support account switching."
                .to_string(),
        );
    }
    match operation {
        ClaudeSwapAccountOperation::Switch if account.is_active => {
            Err("That claude-swap account is already active.".to_string())
        }
        ClaudeSwapAccountOperation::Switch => {
            Err("That claude-swap account is not available for switching.".to_string())
        }
        ClaudeSwapAccountOperation::Reauthenticate => Err(
            "That claude-swap account does not currently require re-authentication.".to_string(),
        ),
    }
}

fn reauthentication_is_repaired(account: &ClaudeSwapAccountRow) -> bool {
    account.is_active && account.usage_status == ClaudeSwapUsageStatus::Ok
}

fn switch_is_reconciled(account: &ClaudeSwapAccountRow) -> bool {
    account.is_active
}

fn run_claude_swap_operation(
    config: &ClaudeSwapConfig,
    slot: u32,
    operation: ClaudeSwapAccountOperation,
) -> Result<ClaudeSwapMutationOutcome, String> {
    let _credentials = accounts::CREDENTIAL_OPERATION.blocking_lock();
    let before = claude_swap::read_account_list(&config.executable_path, config.source)
        .map_err(|error| error.to_string())?;
    let account = account_row_for_slot(&before, slot)?;
    validate_claude_swap_operation(operation, config.source, &before, account)?;

    let result = claude_swap::switch_account(&config.executable_path, slot)
        .map_err(|error| error.to_string())?;
    if !result.switched {
        return Err(result.reason);
    }
    let after = match claude_swap::read_account_list(&config.executable_path, config.source) {
        Ok(list) => list,
        Err(error) => {
            return Ok(ClaudeSwapMutationOutcome::applied_unconfirmed(format!(
                "claude-swap account change was applied, but confirmation failed: {error}"
            )));
        }
    };
    let account = match account_row_for_slot(&after, slot) {
        Ok(account) => account,
        Err(error) => return Ok(ClaudeSwapMutationOutcome::applied_unconfirmed(error)),
    };
    let confirmed = match operation {
        ClaudeSwapAccountOperation::Switch => switch_is_reconciled(account),
        ClaudeSwapAccountOperation::Reauthenticate => reauthentication_is_repaired(account),
    };
    if confirmed {
        Ok(ClaudeSwapMutationOutcome::confirmed())
    } else {
        Ok(ClaudeSwapMutationOutcome::applied_unconfirmed(
            "claude-swap account change completed without a confirmed active account.",
        ))
    }
}

async fn finish_claude_swap_mutation(
    app: tauri::AppHandle,
    outcome: ClaudeSwapMutationOutcome,
) -> Result<claude_reconciliation::ClaudeReconciliationSnapshot, String> {
    if !outcome.applied {
        return Err(outcome
            .error
            .unwrap_or_else(|| "Claude account operation was not applied.".to_string()));
    }
    let reconciliation = refresh_after_claude_change(app).await?;
    match outcome.error {
        Some(operation_error) => Err(operation_error),
        None => Ok(reconciliation),
    }
}

#[tauri::command]
pub async fn claude_swap_accounts_list(
    app: tauri::AppHandle,
) -> Result<ClaudeSwapAccountsState, String> {
    // The read number is taken before the subprocess runs, so an older read that
    // finishes late cannot overwrite a newer one in the Overview cache.
    let read = begin_pool_read(&app);
    let (state, observation) = tauri::async_runtime::spawn_blocking(claude_swap_accounts_state)
        .await
        .map_err(|e| e.to_string())?;
    if let Some(observation) = observation {
        record_observation(&app, read, &observation);
    }
    Ok(state)
}

#[tauri::command]
pub async fn claude_swap_account_switch(
    app: tauri::AppHandle,
    slot: u32,
) -> Result<claude_reconciliation::ClaudeReconciliationSnapshot, String> {
    // MUTATION is held for the whole command body, including
    // `finish_claude_swap_mutation`'s awaited provider refresh below. This is
    // deliberate: it serializes account mutations across the full
    // reconciliation, so other add/save/remove operations fail fast with
    // "already in progress" instead of racing the swap. The refresh is bounded,
    // so the lock window stays finite.
    let _mutation = MUTATION
        .try_lock()
        .map_err(|_| "A Claude account operation is already in progress.")?;
    let config = ClaudeSwapConfig::require_enabled()?;
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        run_claude_swap_operation(&config, slot, ClaudeSwapAccountOperation::Switch)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    finish_claude_swap_mutation(app, outcome).await
}

/// Re-authenticate an active slot whose current Claude credential belongs to a
/// different account. The source-owned fixed-slot operation is reused without
/// a force flag, and success is reported only after a fresh list confirms the
/// foreign-credential marker is gone.
#[tauri::command]
pub async fn claude_swap_account_reauthenticate(
    app: tauri::AppHandle,
    slot: u32,
) -> Result<claude_reconciliation::ClaudeReconciliationSnapshot, String> {
    let _mutation = MUTATION
        .try_lock()
        .map_err(|_| "A Claude account operation is already in progress.")?;
    let config = ClaudeSwapConfig::require_enabled()?;
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        run_claude_swap_operation(&config, slot, ClaudeSwapAccountOperation::Reauthenticate)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    finish_claude_swap_mutation(app, outcome).await
}

fn changed(app: &tauri::AppHandle) {
    let _emit = app.emit(crate::events::CLAUDE_ACCOUNTS_UPDATED, ());
    let handle = app.clone();
    let _dispatch = app.run_on_main_thread(move || crate::tray_bridge::rebuild_tray_menu(&handle));
}

#[tauri::command]
pub async fn claude_account_add(app: tauri::AppHandle, id: Option<String>) -> Result<(), String> {
    let _mutation = MUTATION
        .try_lock()
        .map_err(|_| "A Claude account operation is already in progress.")?;
    accounts::begin_login();
    let login = tauri::async_runtime::spawn_blocking(accounts::login)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let _credentials = accounts::CREDENTIAL_OPERATION.lock().await;
    AccountManager::new()
        .and_then(|m| match id.as_deref() {
            Some(id) => m.reauthenticate(id, login),
            None => m.import(login),
        })
        .map_err(|e| e.to_string())?;
    crate::auto_resume::clear(&app, ProviderId::Claude);
    drop(_credentials);
    refresh_after_claude_change(app).await.map(|_| ())
}

#[tauri::command]
pub fn claude_account_cancel_login() {
    accounts::cancel_login();
}

/// Compare the standalone usage credentials the saved Claude account fetches
/// with across `apply`. Returns `false` while Claude Code's own login is read
/// (the saved account is not fetched). A snapshot that fails before or after
/// `apply` counts as changed, so a read failure never blocks the change or
/// fails the command after it happened.
fn standalone_credentials_changed(
    manager: &AccountManager,
    apply: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if codexbar::settings::Settings::load().claude_allow_reading_claude_code_credentials {
        apply()?;
        return Ok(false);
    }
    let before = manager.standalone_usage_credentials_snapshot();
    if let Err(error) = &before {
        tracing::warn!("Claude standalone credentials snapshot before change failed: {error}");
    }
    apply()?;
    let after = manager.standalone_usage_credentials_snapshot();
    if let Err(error) = &after {
        tracing::warn!("Claude standalone credentials snapshot after change failed: {error}");
    }
    Ok(match (before, after) {
        (Ok(before), Ok(after)) => before != after,
        _ => true,
    })
}

#[tauri::command]
pub async fn claude_account_save_current(app: tauri::AppHandle) -> Result<(), String> {
    let _mutation = MUTATION
        .try_lock()
        .map_err(|_| "A Claude account operation is already in progress.")?;
    let _credentials = accounts::CREDENTIAL_OPERATION.lock().await;
    let manager = AccountManager::new().map_err(|e| e.to_string())?;
    let credentials_changed = standalone_credentials_changed(&manager, || {
        manager.save_current().map_err(|e| e.to_string())?;
        crate::auto_resume::clear(&app, ProviderId::Claude);
        Ok(())
    })?;
    if credentials_changed {
        super::provider_refresh::credentials_changed(&app, ProviderId::Claude);
    }
    changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn claude_account_remove(app: tauri::AppHandle, id: String) -> Result<(), String> {
    let _mutation = MUTATION
        .try_lock()
        .map_err(|_| "A Claude account operation is already in progress.")?;
    let _credentials = accounts::CREDENTIAL_OPERATION.lock().await;
    let manager = AccountManager::new().map_err(|e| e.to_string())?;
    let credentials_changed = standalone_credentials_changed(&manager, || {
        manager.remove(&id).map_err(|e| e.to_string())?;
        super::forget_managed_account(&app, &id);
        crate::auto_resume::clear(&app, ProviderId::Claude);
        Ok(())
    })?;
    if credentials_changed {
        super::provider_refresh::credentials_changed(&app, ProviderId::Claude);
    }
    changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn claude_account_switch(
    app: tauri::AppHandle,
    id: String,
) -> Result<claude_reconciliation::ClaudeReconciliationSnapshot, String> {
    let _mutation = MUTATION
        .try_lock()
        .map_err(|_| "A Claude account operation is already in progress.")?;
    let _credentials = accounts::CREDENTIAL_OPERATION.lock().await;
    tauri::async_runtime::spawn_blocking(move || {
        accounts::require_cli_closed()?;
        AccountManager::new()?.switch(&id)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    drop(_credentials);
    refresh_after_claude_change(app).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account_list(
        active: bool,
        status: &str,
        supports_account_switching: bool,
    ) -> ClaudeSwapAccountList {
        let raw = serde_json::json!({
            "schemaVersion": 1,
            "activeAccountNumber": if active { serde_json::json!(1) } else { serde_json::Value::Null },
            "supportsAccountSwitching": supports_account_switching,
            "accounts": [{
                "number": 1,
                "email": "test@example.com",
                "active": active,
                "usageStatus": status
            }]
        });
        codexbar::providers::claude::claude_swap::parse_account_list(&raw.to_string())
            .expect("fixture should parse")
    }

    fn account_row(active: bool, status: &str) -> ClaudeSwapAccountRow {
        account_list(active, status, true)
            .accounts
            .into_iter()
            .next()
            .expect("fixture should contain one account")
    }

    #[test]
    fn operation_validation_uses_the_projected_action_state() {
        let switchable = account_list(false, "ok", true);
        assert!(
            validate_claude_swap_operation(
                ClaudeSwapAccountOperation::Switch,
                ClaudeSwapAccountSource::ClaudeSwap,
                &switchable,
                &switchable.accounts[0]
            )
            .is_ok()
        );

        let blocked = account_list(false, "no_credentials", true);
        assert_eq!(
            validate_claude_swap_operation(
                ClaudeSwapAccountOperation::Switch,
                ClaudeSwapAccountSource::ClaudeSwap,
                &blocked,
                &blocked.accounts[0]
            ),
            Err("That claude-swap account is not available for switching.".to_string())
        );
    }

    #[test]
    fn read_only_adapter_rejects_switch_and_reauthenticate() {
        let expected = Err(
            "This claude-swap adapter is read-only and does not support account switching."
                .to_string(),
        );
        let inactive = account_list(false, "ok", false);
        assert_eq!(
            validate_claude_swap_operation(
                ClaudeSwapAccountOperation::Switch,
                ClaudeSwapAccountSource::ClaudeSwap,
                &inactive,
                &inactive.accounts[0]
            ),
            expected
        );
        let foreign = account_list(true, "foreign_credential", false);
        assert_eq!(
            validate_claude_swap_operation(
                ClaudeSwapAccountOperation::Reauthenticate,
                ClaudeSwapAccountSource::ClaudeSwap,
                &foreign,
                &foreign.accounts[0]
            ),
            expected
        );
        // The same row is accepted when the adapter supports switching.
        let switching = account_list(true, "foreign_credential", true);
        assert!(
            validate_claude_swap_operation(
                ClaudeSwapAccountOperation::Reauthenticate,
                ClaudeSwapAccountSource::ClaudeSwap,
                &switching,
                &switching.accounts[0]
            )
            .is_ok()
        );
    }

    /// tcr is refused even when a list claims switching support, so a switch
    /// can never run `cswap` arguments against the tcr executable.
    #[test]
    fn tcr_source_rejects_switch_and_reauthenticate() {
        let expected = Err(
            "tcr picks the account for each request; CodexBar does not switch its accounts."
                .to_string(),
        );
        let switchable = account_list(false, "ok", true);
        assert_eq!(
            validate_claude_swap_operation(
                ClaudeSwapAccountOperation::Switch,
                ClaudeSwapAccountSource::Tcr,
                &switchable,
                &switchable.accounts[0]
            ),
            expected
        );
        let foreign = account_list(true, "foreign_credential", true);
        assert_eq!(
            validate_claude_swap_operation(
                ClaudeSwapAccountOperation::Reauthenticate,
                ClaudeSwapAccountSource::Tcr,
                &foreign,
                &foreign.accounts[0]
            ),
            expected
        );
    }

    #[test]
    fn reauthentication_confirmation_requires_a_live_ok_status() {
        assert!(reauthentication_is_repaired(&account_row(true, "ok")));
        assert!(!reauthentication_is_repaired(&account_row(
            true,
            "no_credentials"
        )));
        assert!(!reauthentication_is_repaired(&account_row(true, "unknown")));
    }

    #[test]
    fn switch_reconciliation_requires_the_requested_slot_to_be_active() {
        assert!(switch_is_reconciled(&account_row(true, "ok")));
        assert!(!switch_is_reconciled(&account_row(false, "ok")));
    }

    #[test]
    fn applied_but_unconfirmed_outcome_remains_refreshable() {
        let outcome = ClaudeSwapMutationOutcome::applied_unconfirmed("confirmation unavailable");
        assert!(outcome.applied);
        assert_eq!(outcome.error.as_deref(), Some("confirmation unavailable"));
        assert_eq!(ClaudeSwapMutationOutcome::confirmed().error, None);
    }

    #[test]
    fn grace_timeout_returns_the_explicit_pending_snapshot() {
        let pending = claude_reconciliation::ClaudeReconciliationSnapshot {
            generation: 7,
            status: claude_reconciliation::ClaudeReconciliationStatus::Pending,
            provider_refresh_generation: None,
            detail: "refreshing".to_string(),
        };
        assert_eq!(grace_outcome(None, &pending), pending);
    }

    #[test]
    fn switching_invalidates_old_identity_usage_and_inflight_results() {
        let mut state = AppState::new();
        let mut old = invalidate_account_usage(&mut state, ProviderId::Claude);
        old.account_email = Some("old@example.com".into());
        old.plan_name = Some("old-plan".into());
        old.error = None;
        old.primary.used_percent = 80.0;
        state.provider_cache = vec![old];
        state.is_refreshing = true;
        state
            .transient_provider_failure_counts
            .insert(ProviderId::Claude, 1);
        let generation = state.provider_refresh_generation;
        let pending = invalidate_account_usage(&mut state, ProviderId::Claude);
        assert!(pending.account_email.is_none());
        assert!(pending.plan_name.is_none());
        assert!(pending.error.is_some());
        assert_eq!(pending.primary.used_percent, 0.0);
        assert_eq!(state.provider_cache.len(), 1);
        assert!(state.provider_cache[0].error.is_some());
        assert_ne!(state.provider_refresh_generation, generation);
        assert!(!state.is_refreshing);
        assert!(
            !state
                .transient_provider_failure_counts
                .contains_key(&ProviderId::Claude)
        );
    }
}
