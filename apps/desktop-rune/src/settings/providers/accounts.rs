//! Providers pane: token and Codex accounts. Claude, Claude swap and Grok accounts are not
//! ported yet.
use std::collections::HashSet;
use std::time::Duration;

use codexbar::codex_accounts::{
    AccountStore, AccountUsageSnapshot, CodexAccount, CodexAccountApi, CodexAccountManager,
    CodexAccountManagerError, CodexAccountRuntime, CodexAccountSource, CodexApiError,
    RegistryOperation, SnapshotStore, display_names_by_id, ordinals_by_id, restart_codex_desktop,
};
use codexbar::core::{ProviderId, TokenAccountSupport};
use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, col, el, row, text};
use rune_kit::Kit;

use crate::settings::SettingsWin;
use crate::settings::ui;

mod token;

/// How long a Codex usage fetch may run before it is reported as timed out.
const FETCH_TIMEOUT_SECONDS: u64 = 60;

#[derive(Default)]
pub struct State {
    token: token::TokenDrafts,
    codex: CodexUi,
}

#[derive(Default)]
struct CodexUi {
    busy: bool,
    error: Option<String>,
    switch: Option<SwitchNote>,
    needs_auth: HashSet<String>,
}

struct SwitchNote {
    switch_id: String,
    restore: bool,
}

#[derive(Clone)]
enum CodexAct {
    Add,
    Switch(String),
    Fetch(String),
    Remove(String),
    Restart(String),
    Reauth(String),
}

/// This part's groups for provider `id`, in Tauri order. Empty when the provider has none.
pub fn sections(
    s: &SettingsWin,
    id: ProviderId,
    _cx: &mut Cx<SettingsWin>,
    k: &Kit,
    _layer: &mut Vec<El>,
) -> Vec<El> {
    let mut groups = Vec::new();
    if let Some(support) = TokenAccountSupport::for_provider(id) {
        groups.push(token::token_group(s, id, &support, k));
    }
    if matches!(id, ProviderId::Codex) {
        groups.push(codex_group(s));
    }
    groups
}

fn codex_group(s: &SettingsWin) -> El {
    let codex = &s.panes.providers.accounts.codex;
    let accounts = load_codex_accounts().unwrap_or_default();
    let names = display_names_by_id(&accounts);
    let ordinals = ordinals_by_id(&accounts);
    let snapshots = SnapshotStore::new().load().unwrap_or_default();
    let mut rows = vec![status_text(&s.t(K::CodexAccountsHint))];
    if let Some(note) = &codex.switch {
        rows.push(status_text(&s.t(K::CodexSwitchSuccess)));
        if note.restore {
            rows.push(status_text(&s.t(K::CodexSwitchRestartPrompt)));
            rows.push(action_button(
                "codex-restart".to_owned(),
                &s.t(K::CodexAccountsRestartDesktop),
                true,
                codex.busy,
                CodexAct::Restart(note.switch_id.clone()),
            ));
        }
    }
    if let Some(message) = &codex.error {
        rows.push(error_text(message));
    }
    if accounts.is_empty() {
        rows.push(status_text(&s.t(K::CodexAccountsEmpty)));
    }
    for (index, account) in accounts.iter().enumerate() {
        let id = account.id.to_string();
        let name = if s.settings.hide_personal_info {
            match ordinals.get(&account.id) {
                Some(ordinal) => format!("{} {ordinal}", s.t(K::Account).trim()),
                None => "••••".to_owned(),
            }
        } else {
            names
                .get(&account.id)
                .cloned()
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let source = if matches!(account.source, CodexAccountSource::Ambient) {
            s.t(K::CodexAccountsSourceAmbient)
        } else {
            s.t(K::CodexAccountsSourceManaged)
        };
        let snapshot = snapshots
            .get(&account.id)
            .filter(|snapshot| snapshot_belongs(account, snapshot));
        let usage = codex_usage_line(snapshot, s);
        let needs_auth = codex.needs_auth.contains(&id);
        rows.push(codex_account_card(
            s, index, &id, &name, &source, &usage, needs_auth,
        ));
    }
    rows.push(action_button(
        "codex-add".to_owned(),
        &s.t(K::CodexAccountsAddButton),
        true,
        codex.busy,
        CodexAct::Add,
    ));
    ui::group(
        "provider-codex-accounts-group",
        Some(&s.t(K::CodexAccountsTitle)),
        rows,
        None,
    )
}

fn codex_account_card(
    s: &SettingsWin,
    index: usize,
    id: &str,
    name: &str,
    source: &str,
    usage: &str,
    needs_auth: bool,
) -> El {
    let busy = s.panes.providers.accounts.codex.busy;
    let mut buttons = vec![
        action_button(
            format!("codex-fetch-{index}"),
            &s.t(K::CodexAccountsFetchButton),
            false,
            busy,
            CodexAct::Fetch(id.to_owned()),
        ),
        action_button(
            format!("codex-switch-{index}"),
            &s.t(K::CodexAccountsSwitchButton),
            true,
            busy,
            CodexAct::Switch(id.to_owned()),
        ),
        action_button(
            format!("codex-remove-{index}"),
            &s.t(K::CodexAccountsRemoveButton),
            false,
            busy,
            CodexAct::Remove(id.to_owned()),
        ),
    ];
    if needs_auth {
        buttons.push(action_button(
            format!("codex-reauth-{index}"),
            &s.t(K::CodexAccountsReauthenticateButton),
            false,
            busy,
            CodexAct::Reauth(id.to_owned()),
        ));
    }
    let usage_box = el()
        .key(format!("codex-usage-{index}"))
        .px(8.0)
        .py(4.0)
        .radius(6.0)
        .fill(Color::srgb(0xffffff).alpha(0.05))
        .child(status_text(usage));
    col()
        .key(format!("codex-account-{index}"))
        .gap(6.0)
        .py(10.0)
        .child(
            text(name)
                .font(TextStyle::new(13.0, 650.0))
                .color(ui::pal().text),
        )
        .child(status_text(source))
        .child(usage_box)
        .child(row().gap(8.0).flex_wrap().children(buttons))
}

fn action_button(key: String, label: &str, primary: bool, busy: bool, act: CodexAct) -> El {
    let p = ui::pal();
    let button = el()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .px(12.0)
        .py(5.0)
        .radius(6.0)
        .fill(if primary { p.accent } else { ui::tint(0.08) })
        .hover(if primary {
            p.accent.alpha(0.85)
        } else {
            ui::tint(0.14)
        })
        .child(
            text(label)
                .key("label")
                .font(TextStyle::new(12.5, 600.0))
                .color(if primary {
                    Color::srgb(0xffffff)
                } else {
                    p.text
                })
                .a11y_hidden(),
        );
    if busy {
        button.opacity(0.45)
    } else {
        button.on_press(move |s: &mut SettingsWin| codex_action(s, act.clone()))
    }
}

fn status_text(value: &str) -> El {
    text(value)
        .font(TextStyle::new(12.0, 400.0))
        .color(ui::pal().text_2)
        .wrap()
}

fn error_text(value: &str) -> El {
    text(value)
        .font(TextStyle::new(12.0, 400.0))
        .color(ui::pal().error)
        .wrap()
}

fn codex_usage_line(snapshot: Option<&AccountUsageSnapshot>, s: &SettingsWin) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(snapshot) = snapshot {
        if let Some(plan) = snapshot.plan.as_deref().filter(|plan| !plan.is_empty()) {
            parts.push(plan.to_owned());
        }
        for window in [&snapshot.primary_window, &snapshot.secondary_window]
            .into_iter()
            .flatten()
        {
            let minutes = (window.limit_window_seconds > 0)
                .then(|| window.limit_window_seconds as f64 / 60.0);
            parts.push(format_window(
                window.used_percent,
                minutes,
                s.settings.show_as_used,
                &s.t(K::PanelUsedSuffix),
                &s.t(K::PanelLeftSuffix),
            ));
        }
    }
    if parts.is_empty() {
        s.t(K::CodexAccountsUsageUnavailable)
    } else {
        parts.join(" \u{b7} ")
    }
}

fn format_window(
    used: f64,
    minutes: Option<f64>,
    show_as_used: bool,
    used_label: &str,
    left_label: &str,
) -> String {
    let used = used.round().clamp(0.0, 100.0) as i64;
    let percent = if show_as_used {
        format!("{used}% {used_label}")
    } else {
        format!("{}% {left_label}", 100 - used)
    };
    match minutes.map(|minutes| minutes.round() as i64) {
        Some(minutes) if minutes > 0 && minutes % 1440 == 0 => {
            format!("{}d {percent}", minutes / 1440)
        }
        Some(minutes) if minutes > 0 && minutes % 60 == 0 => format!("{}h {percent}", minutes / 60),
        _ => percent,
    }
}

fn codex_action(s: &mut SettingsWin, act: CodexAct) {
    if s.panes.providers.accounts.codex.busy {
        return;
    }
    let Some(handle) = super::super::handle() else {
        return;
    };
    let restarted = matches!(act, CodexAct::Restart(_));
    let clears_switch = matches!(
        act,
        CodexAct::Add | CodexAct::Switch(_) | CodexAct::Remove(_)
    );
    let codex = &mut s.panes.providers.accounts.codex;
    codex.busy = true;
    codex.error = None;
    if clears_switch {
        codex.switch = None;
    }
    std::thread::spawn(move || {
        let mut auth = None;
        let outcome = run_codex_action(act, &mut auth);
        handle.update(move |s: &mut SettingsWin, _tx| {
            let codex = &mut s.panes.providers.accounts.codex;
            codex.busy = false;
            if let Some((id, needs_sign_in)) = auth {
                apply_needs_auth(&mut codex.needs_auth, &id, needs_sign_in);
            }
            match outcome {
                Ok(note) => {
                    if restarted {
                        codex.switch = None;
                    }
                    if let Some(note) = note {
                        codex.switch = Some(note);
                    }
                    crate::shell::settings_changed(&s.settings);
                }
                Err(message) => codex.error = Some(message),
            }
        });
    });
}

fn run_codex_action(
    act: CodexAct,
    auth: &mut Option<(String, bool)>,
) -> Result<Option<SwitchNote>, String> {
    let runtime = CodexAccountRuntime::new();
    let _guard = match act {
        CodexAct::Fetch(_) => None,
        _ => Some(
            runtime
                .try_begin_mutation()
                .map_err(|error| user_message(&error))?,
        ),
    };
    let manager = CodexAccountManager::new();
    match act {
        CodexAct::Add => {
            manager
                .add_managed_account(None)
                .map_err(|error| user_message(&error))?;
            refresh_persisted(RegistryOperation::AddOrReauth)?;
            Ok(None)
        }
        CodexAct::Switch(id) => {
            let target = find_account(&load_codex_accounts()?, &id)?;
            let persisted = AccountStore::new()
                .load_accounts()
                .map_err(|error| error.to_string())?;
            let result = manager
                .switch_active_account(&target, &persisted)
                .map_err(|error| user_message(&error))?;
            runtime
                .remember_restart(&result)
                .map_err(|error| user_message(&error))?;
            if let Some(account) = &result.materialized_account {
                let _ = persist_materialized(account);
            }
            refresh_persisted(RegistryOperation::RegistryWrite)?;
            Ok(Some(SwitchNote {
                switch_id: result.switch_id.to_string(),
                restore: result.desktop_session_restore_path.is_some(),
            }))
        }
        CodexAct::Remove(id) => {
            let target = find_account(&load_codex_accounts()?, &id)?;
            let saved = AccountStore::new()
                .load_accounts()
                .map_err(|error| error.to_string())?;
            manager
                .remove_managed_files_if_owned(&target, &saved)
                .map_err(|error| user_message(&error))?;
            runtime
                .invalidate_restart_for_removed_account(&target)
                .map_err(|error| user_message(&error))?;
            let remaining: Vec<CodexAccount> = saved
                .into_iter()
                .filter(|account| account.id != target.id)
                .collect();
            persist_codex_accounts(RegistryOperation::Remove, &remaining)?;
            *auth = Some((target.id.to_string(), false));
            Ok(None)
        }
        CodexAct::Restart(switch_id) => {
            let ambient = manager.discover_ambient_account(&[]);
            let pending = runtime
                .pending_restart_for(&switch_id, ambient.as_ref())
                .map_err(|error| user_message(&error))?;
            restart_codex_desktop(
                0.8,
                None,
                pending.desktop_session_backup_path.as_deref(),
                pending.desktop_session_restore_path.as_deref(),
            )
            .map_err(|error| error.to_string())?;
            runtime
                .clear_pending_restart()
                .map_err(|error| user_message(&error))?;
            Ok(None)
        }
        CodexAct::Fetch(id) => {
            let target = find_account(&load_codex_accounts()?, &id)?;
            let runtime_for_fetch = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?;
            let api = CodexAccountApi::new();
            let result = runtime_for_fetch.block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(FETCH_TIMEOUT_SECONDS),
                    api.fetch_snapshot_for_workspace(
                        &target.codex_home_path,
                        target.email_hint.as_deref(),
                        target.workspace_account_id.as_deref(),
                        true,
                    ),
                )
                .await
            });
            match result {
                Err(_elapsed) => {
                    *auth = Some((id, false));
                    Err("Timed out waiting for the Codex usage API.".to_owned())
                }
                Ok(Err(error)) => {
                    *auth = Some((id, error.state_kind().needs_sign_in()));
                    Err(api_message(&error))
                }
                Ok(Ok(snapshot)) => {
                    *auth = Some((id.clone(), false));
                    let current = load_codex_accounts()?;
                    if let Some(account) =
                        current.iter().find(|account| account.id.to_string() == id)
                    {
                        if snapshot_belongs(account, &snapshot) {
                            let store = SnapshotStore::new();
                            let mut snapshots = store.load().unwrap_or_default();
                            snapshots.insert(account.id, snapshot);
                            store.save(&snapshots).map_err(|error| error.to_string())?;
                        }
                    }
                    refresh_persisted(RegistryOperation::RegistryWrite)?;
                    Ok(None)
                }
            }
        }
        CodexAct::Reauth(id) => {
            let target = find_account(&load_codex_accounts()?, &id)?;
            manager
                .reauthenticate(&target, None)
                .map_err(|error| user_message(&error))?;
            *auth = Some((id, false));
            refresh_persisted(RegistryOperation::AddOrReauth)?;
            Ok(None)
        }
    }
}

fn load_codex_accounts() -> Result<Vec<CodexAccount>, String> {
    let stored = AccountStore::new()
        .load_accounts()
        .map_err(|error| error.to_string())?;
    let manager = CodexAccountManager::new();
    let managed = manager
        .discover_managed_accounts(&stored)
        .unwrap_or_default();
    let ambient = manager.discover_ambient_account(&stored);
    Ok(reconcile(&stored, &managed, ambient))
}

fn reconcile(
    existing: &[CodexAccount],
    managed: &[CodexAccount],
    ambient: Option<CodexAccount>,
) -> Vec<CodexAccount> {
    let mut merged = managed.to_vec();
    if let Some(ambient) = ambient {
        if let Some(entry) = merged.iter_mut().find(|account| account.matches(&ambient)) {
            entry.merge_from(&ambient);
        } else {
            merged.push(ambient);
        }
    }
    let mut out: Vec<CodexAccount> = existing
        .iter()
        .filter(|account| account.source.owns_files())
        .filter(|account| {
            !managed.iter().any(|fresh| {
                fresh.standardized_home_path() == account.standardized_home_path()
                    && !fresh.matches(account)
            })
        })
        .map(|account| {
            let mut account = account.clone();
            if let Some(fresh) = managed.iter().find(|fresh| fresh.matches(&account)) {
                account.merge_from(fresh);
            }
            account
        })
        .collect();
    for candidate in &merged {
        if !out.iter().any(|account| account.matches(candidate)) {
            out.push(candidate.clone());
        }
    }
    out
}

fn snapshot_belongs(account: &CodexAccount, snapshot: &AccountUsageSnapshot) -> bool {
    let workspace = snapshot
        .provider_account_id
        .as_deref()
        .map(|id| id.trim().to_lowercase())
        .filter(|id| !id.is_empty());
    match (account.effective_workspace_account_id(), workspace) {
        (Some(expected), Some(actual)) => expected == actual,
        (None, None) => true,
        _ => false,
    }
}

fn find_account(listed: &[CodexAccount], id: &str) -> Result<CodexAccount, String> {
    listed
        .iter()
        .find(|account| account.id.to_string() == id)
        .cloned()
        .ok_or_else(|| "Codex account not found.".to_owned())
}

fn persist_codex_accounts(
    operation: RegistryOperation,
    accounts: &[CodexAccount],
) -> Result<(), String> {
    let store = AccountStore::new();
    let (_, removed) = store.load().map_err(|error| error.to_string())?;
    store
        .save_with_operation(accounts, Some(removed.as_slice()), operation)
        .map_err(|error| error.to_string())
}

fn refresh_persisted(operation: RegistryOperation) -> Result<(), String> {
    let accounts = load_codex_accounts()?;
    persist_codex_accounts(operation, &accounts)
}

fn persist_materialized(account: &CodexAccount) -> Result<(), String> {
    let mut accounts = AccountStore::new()
        .load_accounts()
        .map_err(|error| error.to_string())?;
    match accounts.iter_mut().find(|entry| entry.id == account.id) {
        Some(entry) => *entry = account.clone(),
        None => accounts.push(account.clone()),
    }
    persist_codex_accounts(RegistryOperation::RegistryWrite, &accounts)
}

fn apply_needs_auth(set: &mut HashSet<String>, id: &str, needs_sign_in: bool) {
    if needs_sign_in {
        set.insert(id.to_owned());
    } else {
        set.remove(id);
    }
}

fn user_message(error: &CodexAccountManagerError) -> String {
    match error {
        CodexAccountManagerError::Message(message) => message.clone(),
        CodexAccountManagerError::Io(error) => error.to_string(),
    }
}

fn api_message(error: &CodexApiError) -> String {
    match error {
        CodexApiError::AuthenticationRequired(message)
        | CodexApiError::SessionExpired(message)
        | CodexApiError::PermissionDenied(message)
        | CodexApiError::Message(message) => message.clone(),
        CodexApiError::Network(error) => format!("network error: {error}"),
        CodexApiError::Parse(error) => format!("failed to parse Codex payload: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_window_matches_gpui_labels() {
        assert_eq!(
            format_window(25.0, Some(10080.0), true, "used", "left"),
            "7d 25% used"
        );
        assert_eq!(
            format_window(25.0, Some(120.0), false, "used", "left"),
            "2h 75% left"
        );
        assert_eq!(
            format_window(25.0, Some(90.0), true, "used", "left"),
            "25% used"
        );
        assert_eq!(
            format_window(150.0, None, true, "used", "left"),
            "100% used"
        );
        assert_eq!(
            format_window(-5.0, None, false, "used", "left"),
            "100% left"
        );
    }

    #[test]
    fn apply_needs_auth_inserts_and_removes() {
        let mut set = HashSet::new();
        apply_needs_auth(&mut set, "a", true);
        assert!(set.contains("a"));
        apply_needs_auth(&mut set, "a", false);
        assert!(!set.contains("a"));
    }
}
