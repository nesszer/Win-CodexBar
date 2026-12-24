//! Codex accounts section of the Providers pane. Port of
//! `CodexAccountsSection.tsx`, backed by `codexbar::codex_accounts`.
//!
//! Ported: the hint, the account list (always shown, as in Tauri), the empty
//! state, account names (masked when personal info is hidden), the per-account
//! Ambient/Managed source caption, the usage line, Add account, Refresh usage,
//! Switch, Remove, Reauthenticate, the switch success note, the restart-desktop
//! prompt with its button, and action errors. Actions run on
//! `cx.background_executor()`. They take the account mutation lock the same
//! way the Tauri shell does; Refresh usage takes none.
//!
//! Reauthenticate shows on rows that need sign-in, as Tauri does. The flag
//! comes from two places: the last Refresh usage (session-only, in
//! `CODEX_UI`), and the background Codex lane refresh in `live.rs`, which
//! writes the `model::codex_lane` registry that this file reads.
//!
//! A failed Refresh usage keeps the last good snapshot on the row: the store
//! saves only successful reads. The row does not yet mark that snapshot stale.
//!
//! UI state (busy, last error, last switch) lives in a session-only
//! `thread_local`, because this file is the only one this port may edit.
//!
//! `load_codex_accounts` and `snapshot_belongs` come from `crate::live`
//! (`pub(crate)`), which also runs the lanes. The private copies that were here
//! are gone. `accounts.rs` still has its own private copies (not an owner file).

use std::cell::RefCell;
use std::time::Duration;

use super::*;
use crate::KeyboardFocus;
use crate::accounts::{self, Account, Window};
use crate::live::{load_codex_accounts, snapshot_belongs};
use codexbar::codex_accounts::{
    AccountStore, CodexAccount, CodexAccountApi, CodexAccountManager, CodexAccountManagerError,
    CodexAccountRuntime, CodexAccountSource, CodexApiError, RegistryOperation, SnapshotStore,
    display_names_by_id, ordinals_by_id, restart_codex_desktop,
};

const FETCH_TIMEOUT_SECONDS: u64 = 60;

fn pane_caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.0))
        .text_color(rgb(crate::theme::current().text_2))
        .child(text.into())
}

/// Session-only UI state for the Codex accounts section.
#[derive(Clone)]
struct SwitchNote {
    switch_id: String,
    restore: bool,
}

#[derive(Default)]
struct CodexUi {
    busy: bool,
    error: Option<String>,
    switch: Option<SwitchNote>,
    /// Account ids whose last Refresh usage needed sign-in. Session-only.
    needs_auth: std::collections::HashSet<String>,
}

thread_local! {
    static CODEX_UI: RefCell<CodexUi> = RefCell::new(CodexUi::default());
}

fn codex_state<R>(f: impl FnOnce(&mut CodexUi) -> R) -> R {
    CODEX_UI.with(|state| f(&mut state.borrow_mut()))
}

/// Sets or clears one account's needs-sign-in flag, as Tauri does after each refresh.
fn apply_needs_auth(set: &mut std::collections::HashSet<String>, id: &str, needs: bool) {
    if needs {
        set.insert(id.to_string());
    } else {
        set.remove(id);
    }
}

/// What a button does. The String is the account id, or the switch id for Restart.
#[derive(Clone)]
enum CodexAct {
    Add,
    Switch(String),
    Fetch(String),
    Remove(String),
    Restart(String),
    Reauth(String),
}

fn user_message(error: CodexAccountManagerError) -> String {
    match error {
        CodexAccountManagerError::Message(message) => message,
        CodexAccountManagerError::Io(error) => error.to_string(),
    }
}

fn api_message(error: CodexApiError) -> String {
    match error {
        CodexApiError::AuthenticationRequired(message)
        | CodexApiError::SessionExpired(message)
        | CodexApiError::PermissionDenied(message)
        | CodexApiError::Message(message) => message,
        CodexApiError::Network(error) => format!("network error: {error}"),
        CodexApiError::Parse(error) => format!("failed to parse Codex payload: {error}"),
    }
}

fn find_account<'a>(listed: &'a [CodexAccount], id: &str) -> Result<&'a CodexAccount, String> {
    listed
        .iter()
        .find(|account| account.id.to_string() == id)
        .ok_or_else(|| "Codex account not found.".to_string())
}

/// Runs a step that replaces the login Codex fetches with. It can fail after the
/// new `auth.json` is in place, so usage is invalidated whether or not it succeeds.
fn replace_login<T>(
    invalidate: &mut bool,
    step: impl FnOnce() -> Result<T, CodexAccountManagerError>,
) -> Result<T, String> {
    *invalidate = true;
    step().map_err(user_message)
}

/// Runs one action. Blocking; called only from the background executor.
/// `auth` receives the needs-sign-in flag for the account, when the action sets one.
fn run_codex_action(
    act: CodexAct,
    auth: &mut Option<(String, bool)>,
    invalidate: &mut bool,
) -> Result<Option<SwitchNote>, String> {
    let runtime = CodexAccountRuntime::new();
    let _lock = if matches!(act, CodexAct::Fetch(_)) {
        None
    } else {
        Some(runtime.try_begin_mutation().map_err(user_message)?)
    };
    let manager = CodexAccountManager::new();
    match act {
        CodexAct::Add => {
            manager.add_managed_account(None).map_err(user_message)?;
            refresh_persisted(RegistryOperation::AddOrReauth)?;
            crate::auto_resume::clear(ProviderId::Codex);
            Ok(None)
        }
        CodexAct::Switch(id) => {
            let listed = load_codex_accounts()?;
            let target = find_account(&listed, &id)?.clone();
            let persisted = AccountStore::new()
                .load_accounts()
                .map_err(|error| error.to_string())?;
            let result = replace_login(invalidate, || {
                manager.switch_active_account(&target, &persisted)
            })?;
            runtime.remember_restart(&result).map_err(user_message)?;
            if let Some(materialized) = &result.materialized_account {
                // The Tauri shell logs a failed save here and carries on.
                let _ = persist_materialized(materialized);
            }
            refresh_persisted(RegistryOperation::RegistryWrite)?;
            crate::auto_resume::clear(ProviderId::Codex);
            Ok(Some(SwitchNote {
                switch_id: result.switch_id.to_string(),
                restore: result.desktop_session_restore_path.is_some(),
            }))
        }
        CodexAct::Remove(id) => {
            let listed = load_codex_accounts()?;
            let target = find_account(&listed, &id)?.clone();
            let saved = AccountStore::new()
                .load_accounts()
                .map_err(|error| error.to_string())?;
            // Codex fetches from CODEX_HOME when set; removing that home changes the account.
            let fetched_auth =
                codexbar::codex_accounts::file_locations::resolve_fetched_codex_auth_path(
                    std::env::var("CODEX_HOME").ok().as_deref(),
                    codexbar::codex_accounts::file_locations::ambient_codex_home(),
                );
            let fetched_auth_existed = fetched_auth.is_file();
            let removal = manager
                .remove_managed_files_if_owned(&target, &saved)
                .map_err(user_message);
            let (fetched_auth_removed, removal) =
                codexbar::codex_accounts::file_locations::codex_account_remove_outcome(
                    fetched_auth_existed,
                    fetched_auth.is_file(),
                    removal,
                );
            if fetched_auth_removed {
                *invalidate = true;
            }
            removal?;
            runtime
                .invalidate_restart_for_removed_account(&target)
                .map_err(user_message)?;
            let remaining: Vec<CodexAccount> =
                saved.into_iter().filter(|a| a.id != target.id).collect();
            persist_codex_accounts(RegistryOperation::Remove, &remaining)?;
            *auth = Some((target.id.to_string(), false));
            crate::auto_resume::clear(ProviderId::Codex);
            Ok(None)
        }
        CodexAct::Restart(switch_id) => {
            let ambient = manager.discover_ambient_account(&[]);
            let pending = runtime
                .pending_restart_for(&switch_id, ambient.as_ref())
                .map_err(user_message)?;
            restart_codex_desktop(
                0.8,
                None,
                pending.desktop_session_backup_path.as_deref(),
                pending.desktop_session_restore_path.as_deref(),
            )
            .map_err(|error| error.to_string())?;
            runtime.clear_pending_restart().map_err(user_message)?;
            Ok(None)
        }
        CodexAct::Fetch(id) => {
            let listed = load_codex_accounts()?;
            let target = find_account(&listed, &id)?.clone();
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| error.to_string())?;
            let api = CodexAccountApi::new();
            let fetched = rt.block_on(async {
                // The timeout is created inside the runtime context.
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
            let snapshot = match fetched {
                Err(_elapsed) => {
                    *auth = Some((target.id.to_string(), false));
                    return Err("Timed out waiting for the Codex usage API.".to_string());
                }
                Ok(Err(error)) => {
                    *auth = Some((target.id.to_string(), error.state_kind().needs_sign_in()));
                    return Err(api_message(error));
                }
                Ok(Ok(snapshot)) => snapshot,
            };
            *auth = Some((target.id.to_string(), false));
            // Keep the snapshot only if the account is still listed and the
            // snapshot belongs to its workspace.
            let current = load_codex_accounts()?;
            if let Some(account) = current.iter().find(|a| a.id == target.id)
                && snapshot_belongs(account, &snapshot)
            {
                let store = SnapshotStore::new();
                let mut snapshots = store.load().map_err(|error| error.to_string())?;
                snapshots.insert(account.id, snapshot);
                store.save(&snapshots).map_err(|error| error.to_string())?;
            }
            refresh_persisted(RegistryOperation::RegistryWrite)?;
            Ok(None)
        }
        CodexAct::Reauth(id) => {
            let listed = load_codex_accounts()?;
            let target = find_account(&listed, &id)?.clone();
            replace_login(invalidate, || manager.reauthenticate(&target, None))?;
            *auth = Some((target.id.to_string(), false));
            refresh_persisted(RegistryOperation::AddOrReauth)?;
            Ok(None)
        }
    }
}

/// Codex account rows for the list. Same discovery, labels and usage as the
/// Overview cards, without the merged-accounts gate. The bool is true for the
/// ambient (live) account.
fn codex_rows(fallback_updated: Option<f64>) -> Vec<(Account, bool)> {
    let Ok(accounts) = load_codex_accounts() else {
        return Vec::new();
    };
    let names = display_names_by_id(&accounts);
    let ordinals = ordinals_by_id(&accounts);
    let snapshots = SnapshotStore::new().load().unwrap_or_default();
    accounts
        .iter()
        .map(|a| {
            let usage = snapshots.get(&a.id).filter(|s| snapshot_belongs(a, s));
            let row = accounts::codex_account(
                a.id.to_string(),
                names.get(&a.id).cloned().unwrap_or_default(),
                ordinals.get(&a.id).map(|&n| n as u32),
                usage,
                fallback_updated,
            );
            (row, matches!(a.source, CodexAccountSource::Ambient))
        })
        .collect()
}

/// Starts one action on the background executor and applies its result on the UI thread.
fn codex_action(act: CodexAct, cx: &mut Context<SettingsView>) {
    if codex_state(|u| u.busy) {
        return;
    }
    let restarted = matches!(act, CodexAct::Restart(_));
    let clears_switch = matches!(
        act,
        CodexAct::Add | CodexAct::Switch(_) | CodexAct::Remove(_)
    );
    codex_state(|u| {
        u.busy = true;
        u.error = None;
        if clears_switch {
            u.switch = None;
        }
    });
    let signed_in = matches!(act, CodexAct::Switch(_) | CodexAct::Reauth(_));
    let bg = cx.background_executor().clone();
    cx.notify();
    cx.spawn(async move |this, cx| {
        let (outcome, auth, invalidate) = bg
            .spawn(async move {
                let mut auth = None;
                let mut invalidate = false;
                let outcome = run_codex_action(act, &mut auth, &mut invalidate);
                (outcome, auth, invalidate)
            })
            .await;
        // On the app, so the change counts and the section stops being busy when
        // Settings has closed.
        cx.update(|cx| {
            if invalidate && signed_in {
                crate::account_changed(cx, ProviderId::Codex);
            } else if invalidate {
                crate::credentials_changed(cx, ProviderId::Codex);
            }
            codex_state(|u| {
                u.busy = false;
                if let Some((id, needs)) = auth {
                    apply_needs_auth(&mut u.needs_auth, &id, needs);
                }
            });
            match outcome {
                Ok(note) => {
                    codex_state(|u| {
                        if restarted {
                            u.switch = None;
                        }
                        if let Some(note) = note {
                            u.switch = Some(note);
                        }
                    });
                    crate::refresh_all(cx);
                    crate::tray::sync(cx);
                    crate::settings_changed(cx);
                }
                Err(message) => codex_state(|u| u.error = Some(message)),
            }
        });
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

/// Same look as `tok_button`. A busy button is dimmed and inert.
fn codex_button(
    key: (&'static str, usize),
    label: SharedString,
    act: CodexAct,
    primary: bool,
    busy: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let base = div()
        .id(key)
        .focus_ring(crate::theme::current().accent)
        .flex_none()
        .h(px(27.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .border_1()
        .text_size(px(12.48))
        .font_weight(FontWeight(600.0))
        .whitespace_nowrap()
        .role(Role::Button)
        .aria_label(label.clone())
        .child(label);
    let base = if primary {
        base.text_color(rgb(crate::theme::current().accent))
            .bg(gpui::rgba(0x0a84ff26))
            .border_color(gpui::rgba(0x0a84ff4d))
    } else {
        base.text_color(rgb(crate::theme::current().text))
            .bg(white(0.06))
            .border_color(white(0.10))
    };
    if busy {
        return base.opacity(0.45).into_any_element();
    }
    let el = if primary {
        base.hover(|s| s.bg(gpui::rgba(0x0a84ff40)))
    } else {
        base.hover(|s| s.bg(white(0.10)))
    };
    el.on_press(cx.listener(move |_this, _ev, _window, cx| codex_action(act.clone(), cx)))
        .into_any_element()
}

fn persist_codex_accounts(op: RegistryOperation, accounts: &[CodexAccount]) -> Result<(), String> {
    let store = AccountStore::new();
    let (_existing, removed) = store.load().map_err(|error| error.to_string())?;
    store
        .save_with_operation(accounts, Some(removed.as_slice()), op)
        .map_err(|error| error.to_string())
}

fn refresh_persisted(op: RegistryOperation) -> Result<(), String> {
    let accounts = load_codex_accounts()?;
    persist_codex_accounts(op, &accounts)
}

/// Saves a switch's materialized account into the stored list.
fn persist_materialized(account: &CodexAccount) -> Result<(), String> {
    let mut accounts = AccountStore::new()
        .load_accounts()
        .map_err(|error| error.to_string())?;
    match accounts.iter_mut().find(|a| a.id == account.id) {
        Some(slot) => *slot = account.clone(),
        None => accounts.push(account.clone()),
    }
    persist_codex_accounts(RegistryOperation::RegistryWrite, &accounts)
}

/// Usage text for one window, e.g. "7d 25% used" or "2h 75% left".
fn format_window(
    used: f64,
    minutes: Option<f64>,
    show_as_used: bool,
    used_label: &str,
    left_label: &str,
) -> String {
    let used = used.round().clamp(0.0, 100.0) as i64;
    let pct = if show_as_used {
        format!("{used}% {used_label}")
    } else {
        format!("{}% {left_label}", 100 - used)
    };
    match minutes.map(|m| m.round() as i64) {
        Some(m) if m > 0 && m % 1440 == 0 => format!("{}d {pct}", m / 1440),
        Some(m) if m > 0 && m % 60 == 0 => format!("{}h {pct}", m / 60),
        _ => pct,
    }
}

impl SettingsView {
    pub(crate) fn prov_codex_accounts(&self, _id: ProviderId, cx: &mut Context<Self>) -> Div {
        let fallback_updated = self
            .providers
            .providers
            .iter()
            .find(|p| p.id == "codex")
            .and_then(|p| p.updated_at);
        let list = codex_rows(fallback_updated);
        let (busy, error, switch) = codex_state(|u| (u.busy, u.error.clone(), u.switch.clone()));

        let mut rows: Vec<AnyElement> =
            vec![pane_caption(self.t(K::CodexAccountsHint)).into_any_element()];
        if let Some(note) = switch {
            rows.push(pane_caption(self.t(K::CodexSwitchSuccess)).into_any_element());
            if note.restore {
                rows.push(pane_caption(self.t(K::CodexSwitchRestartPrompt)).into_any_element());
                let restart = codex_button(
                    ("codex-restart", 0),
                    self.t(K::CodexAccountsRestartDesktop),
                    CodexAct::Restart(note.switch_id),
                    true,
                    busy,
                    cx,
                );
                rows.push(restart);
            }
        }
        if let Some(message) = error {
            rows.push(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().error_row))
                    .child(SharedString::from(message))
                    .into_any_element(),
            );
        }
        if list.is_empty() {
            rows.push(pane_caption(self.t(K::CodexAccountsEmpty)).into_any_element());
        } else {
            for (index, (account, ambient)) in list.iter().enumerate() {
                rows.push(
                    self.codex_account_card(account, *ambient, index, busy, cx)
                        .into_any_element(),
                );
            }
        }
        let add = codex_button(
            ("codex-add", 0),
            self.t(K::CodexAccountsAddButton),
            CodexAct::Add,
            true,
            busy,
            cx,
        );
        rows.push(add);
        SettingsView::group(Some(self.t(K::CodexAccountsTitle)), rows, None)
    }

    fn codex_account_card(
        &self,
        account: &Account,
        ambient: bool,
        index: usize,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = if self.settings.hide_personal_info {
            match account.ordinal {
                Some(n) => format!("{} {n}", self.t(K::Account).trim()),
                None => "••••".to_string(),
            }
        } else {
            account.label.trim().to_string()
        };
        let source = if ambient {
            self.t(K::CodexAccountsSourceAmbient)
        } else {
            self.t(K::CodexAccountsSourceManaged)
        };
        let fetch = codex_button(
            ("codex-fetch", index),
            self.t(K::CodexAccountsFetchButton),
            CodexAct::Fetch(account.id.clone()),
            false,
            busy,
            cx,
        );
        let switch = codex_button(
            ("codex-switch", index),
            self.t(K::CodexAccountsSwitchButton),
            CodexAct::Switch(account.id.clone()),
            true,
            busy,
            cx,
        );
        let remove = codex_button(
            ("codex-remove", index),
            self.t(K::CodexAccountsRemoveButton),
            CodexAct::Remove(account.id.clone()),
            false,
            busy,
            cx,
        );
        let needs_auth = codex_state(|u| u.needs_auth.contains(&account.id))
            || crate::model::codex_lane_needs_auth(&account.id);
        let mut buttons = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0))
            .child(fetch)
            .child(switch)
            .child(remove);
        if needs_auth {
            let reauth = codex_button(
                ("codex-reauth", index),
                self.t(K::CodexAccountsReauthenticateButton),
                CodexAct::Reauth(account.id.clone()),
                false,
                busy,
                cx,
            );
            buttons = buttons.child(reauth);
        }
        let usage = div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(white(0.05))
            .text_size(px(12.0))
            .text_color(rgb(crate::theme::current().text_2))
            .child(self.codex_usage_line(account));

        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .py(px(10.0))
            .flex_none()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(650.0))
                    .text_color(rgb(crate::theme::current().text))
                    .child(name),
            )
            .child(pane_caption(source))
            .child(usage)
            .child(buttons)
    }

    fn codex_usage_line(&self, account: &Account) -> SharedString {
        let mut parts: Vec<String> = Vec::new();
        if let Some(plan) = account.plan.as_deref().filter(|p| !p.is_empty()) {
            parts.push(plan.to_string());
        }
        parts.extend(
            [&account.primary, &account.secondary]
                .into_iter()
                .flatten()
                .map(|window| self.codex_window_text(window)),
        );
        if parts.is_empty() {
            self.t(K::CodexAccountsUsageUnavailable)
        } else {
            parts.join(" · ").into()
        }
    }

    fn codex_window_text(&self, window: &Window) -> String {
        format_window(
            window.used,
            window.minutes,
            self.settings.show_as_used,
            &self.t(K::PanelUsedSuffix),
            &self.t(K::PanelLeftSuffix),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{apply_needs_auth, format_window};

    #[test]
    fn window_text_uses_days_and_hours_for_whole_periods() {
        assert_eq!(
            format_window(25.0, Some(10080.0), true, "used", "left"),
            "7d 25% used"
        );
        assert_eq!(
            format_window(25.0, Some(120.0), false, "used", "left"),
            "2h 75% left"
        );
    }

    #[test]
    fn window_text_falls_back_to_percent_only() {
        assert_eq!(
            format_window(25.0, Some(90.0), true, "used", "left"),
            "25% used"
        );
        assert_eq!(format_window(25.0, None, true, "used", "left"), "25% used");
    }

    #[test]
    fn window_text_clamps_percent() {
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
    fn needs_auth_flag_is_set_and_cleared_per_account() {
        let mut set = std::collections::HashSet::new();
        apply_needs_auth(&mut set, "a", true);
        apply_needs_auth(&mut set, "a", true);
        assert_eq!(set.len(), 1);
        assert!(set.contains("a"));
        apply_needs_auth(&mut set, "b", false);
        assert!(!set.contains("b"));
        apply_needs_auth(&mut set, "a", false);
        assert!(set.is_empty());
    }

    #[test]
    fn a_login_step_that_fails_still_invalidates_usage() {
        let mut invalidate = false;
        let result: Result<(), String> = super::replace_login(&mut invalidate, || {
            // What a switch returns when it fails after `auth.json` was replaced.
            Err(super::CodexAccountManagerError::Message(
                "late failure".into(),
            ))
        });
        assert_eq!(result.unwrap_err(), "late failure");
        assert!(invalidate);
    }
}
