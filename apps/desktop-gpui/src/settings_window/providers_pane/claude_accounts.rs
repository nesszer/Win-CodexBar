//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/credentials/ClaudeAccountsSection.tsx (228 lines).
//! Ported. Live: the hint, the signing-in and empty states, each account's label (an
//! "Account N" ordinal or "••••" under hidePersonalInfo, never the email), the meta line (organization
//! and plan), the usage block (quota windows, or the sign-in and check-failed captions), the
//! needs-authentication flag with Refresh login, and the actions Switch, Save current, Remove, Add,
//! Refresh login and Cancel login. Those run on codexbar's Claude account manager on a background
//! thread, then the list reloads, as the Tauri run() does. Reconciliation: a switch begins a generation and
//! shows "reconciling" until the list reloads, then completes it (claude_reconcile.rs), as the Tauri
//! shell does. Still captioned: the swap-accounts section (the real one is claude_swap_accounts.rs).
use super::*;
use crate::claude_reconcile::{
    self, ClaudeReconciliationState, ClaudeReconciliationStatus, ClaudeReconciliationToken,
};
use codexbar::providers::claude::accounts::{self as claude_accounts, AccountManager};
use std::cell::RefCell;
use std::collections::HashMap;

/// One saved or live Claude account, as the list shows it. Plain data, so it can cross threads.
#[derive(Clone)]
struct ClaudeRow {
    id: String,
    email: String,
    organization: Option<String>,
    plan: Option<String>,
    is_active: bool,
    is_saved: bool,
    usage: Option<ClaudeUsage>,
}

/// One quota window, already clamped to 0..100.
#[derive(Clone)]
struct ClaudeWindow {
    used: f64,
    minutes: Option<u32>,
}

/// Usage for one account. `needs_auth` means the saved login must be refreshed.
#[derive(Clone)]
struct ClaudeUsage {
    windows: Vec<ClaudeWindow>,
    needs_auth: bool,
    failed: bool,
    /// Set when no check ran, so the caption shows the reason instead of a quota.
    error: Option<&'static str>,
}

#[derive(Clone)]
enum ClaudeAction {
    Switch(String),
    SaveCurrent,
    Remove(String),
    Reauthenticate(String),
    Add,
}

/// An action plus the status line shown when it succeeds.
#[derive(Clone)]
struct ClaudeOp {
    action: ClaudeAction,
    done: Option<SharedString>,
}

#[derive(Default)]
struct ClaudeSection {
    loaded: bool,
    rows: Vec<ClaudeRow>,
    busy: bool,
    logging_in: bool,
    error: Option<String>,
    message: Option<SharedString>,
    reconcile: ClaudeReconciliationState,
}

thread_local! {
    // Main-thread state for this section only; it stays out of SettingsView.
    static CLAUDE_SECTION: RefCell<ClaudeSection> = RefCell::new(ClaudeSection::default());
}

fn err_text(e: std::io::Error) -> String {
    e.to_string()
}

fn section_caption(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(11.0))
        .text_color(rgb(crate::theme::current().text_2))
        .child(text.into())
}

fn load_claude_rows() -> Result<Vec<ClaudeRow>, String> {
    let accounts = AccountManager::new()
        .and_then(|m| m.list())
        .map_err(err_text)?;
    Ok(accounts
        .into_iter()
        .map(|a| ClaudeRow {
            id: a.id,
            email: a.email,
            organization: a.organization,
            plan: a.plan,
            is_active: a.is_active,
            is_saved: a.is_saved,
            usage: None,
        })
        .collect())
}

/// Process-wide Claude account mutation lock, as the Tauri shell's `MUTATION` try-lock. Shared with
/// the swap accounts section, so a second mutation is refused rather than queued.
static CLAUDE_MUTATION: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The Tauri shell's refusal text. No locale key exists for it.
const CLAUDE_OPERATION_BUSY: &str = "A Claude account operation is already in progress.";

/// The Tauri shell's caption when the credentials setting is off. No locale key exists for it.
const CLAUDE_CREDENTIALS_OFF: &str =
    "Enable Allow reading Claude Code's credentials in Settings to check saved accounts.";

/// Takes the Claude mutation lock, or refuses with the Tauri shell's text when one is running.
pub(crate) fn claude_mutation_guard() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    match CLAUDE_MUTATION.try_lock() {
        Ok(guard) => Ok(guard),
        Err(std::sync::TryLockError::Poisoned(poisoned)) => Ok(poisoned.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => Err(CLAUDE_OPERATION_BUSY.to_string()),
    }
}

/// Compare the standalone usage credentials the saved Claude account fetches
/// with across `apply`, returning `apply`'s result and whether the credentials
/// changed. While Claude Code's own login is read, the saved account is not
/// fetched and there is nothing to compare, so a failed `apply` counts as
/// changed: it may have replaced that login before it failed. A snapshot that
/// fails before or after `apply` also counts as changed, so a read failure never
/// blocks the change.
fn apply_comparing_standalone_credentials<S: PartialEq>(
    read_claude_code_credentials: bool,
    mut snapshot: impl FnMut() -> Result<S, String>,
    apply: impl FnOnce() -> Result<(), String>,
) -> (Result<(), String>, bool) {
    if read_claude_code_credentials {
        let result = apply();
        let failed = result.is_err();
        return (result, failed);
    }
    let before = snapshot();
    if let Err(error) = &before {
        eprintln!("Claude standalone credentials snapshot before change failed: {error}");
    }
    let result = apply();
    let after = snapshot();
    if let Err(error) = &after {
        eprintln!("Claude standalone credentials snapshot after change failed: {error}");
    }
    let changed = match (before, after) {
        (Ok(before), Ok(after)) => before != after,
        _ => true,
    };
    (result, changed)
}

fn standalone_credentials_change(
    manager: &AccountManager,
    apply: impl FnOnce() -> Result<(), String>,
) -> (Result<(), String>, bool) {
    apply_comparing_standalone_credentials(
        Settings::load().claude_allow_reading_claude_code_credentials,
        || {
            manager
                .standalone_usage_credentials_snapshot()
                .map_err(|e| e.to_string())
        },
        apply,
    )
}

/// A switch or a new sign-in invalidates old usage when it succeeded or when the
/// credentials changed, even if it reported an error afterwards.
fn switch_invalidation(result: &Result<(), String>, changed: bool) -> bool {
    result.is_ok() || changed
}

impl ClaudeAction {
    /// Runs on a background thread. Mutations hold the credential lock, as the Tauri shell does.
    /// Sets `invalidate` when the credentials the next fetch uses changed.
    fn run(self, invalidate: &mut bool) -> Result<(), String> {
        match self {
            ClaudeAction::Switch(id) => {
                let _mutation = claude_mutation_guard()?;
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                claude_accounts::require_cli_closed().map_err(err_text)?;
                let manager = AccountManager::new().map_err(err_text)?;
                let (result, changed) = standalone_credentials_change(&manager, || {
                    manager.switch(&id).map_err(err_text)
                });
                if result.is_ok() {
                    crate::auto_resume::clear(ProviderId::Claude);
                }
                *invalidate = switch_invalidation(&result, changed);
                result
            }
            ClaudeAction::SaveCurrent => {
                let _mutation = claude_mutation_guard()?;
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                let manager = AccountManager::new().map_err(err_text)?;
                let (result, changed) = standalone_credentials_change(&manager, || {
                    manager.save_current().map_err(err_text)
                });
                *invalidate = changed;
                result?;
                crate::auto_resume::clear(ProviderId::Claude);
                Ok(())
            }
            ClaudeAction::Remove(id) => {
                let _mutation = claude_mutation_guard()?;
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                let manager = AccountManager::new().map_err(err_text)?;
                let (result, changed) = standalone_credentials_change(&manager, || {
                    manager.remove(&id).map_err(err_text)
                });
                *invalidate = changed;
                result?;
                crate::auto_resume::clear(ProviderId::Claude);
                Ok(())
            }
            ClaudeAction::Reauthenticate(id) => {
                let _mutation = claude_mutation_guard()?;
                claude_accounts::begin_login();
                let login = claude_accounts::login().map_err(err_text)?;
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                let manager = AccountManager::new().map_err(err_text)?;
                let (result, changed) = standalone_credentials_change(&manager, || {
                    manager.reauthenticate(&id, login).map_err(err_text)
                });
                if result.is_ok() {
                    crate::auto_resume::clear(ProviderId::Claude);
                }
                *invalidate = switch_invalidation(&result, changed);
                result
            }
            ClaudeAction::Add => {
                let _mutation = claude_mutation_guard()?;
                claude_accounts::begin_login();
                let login = claude_accounts::login().map_err(err_text)?;
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.import(login))
                    .map_err(err_text)
                    .inspect(|()| {
                        crate::auto_resume::clear(ProviderId::Claude);
                        *invalidate = true;
                    })
            }
        }
    }
}

/// Runs one action (or only the reload when `op` is None) and then reloads the list.
/// Runs a Claude account switch with its reconciliation, as the Switch button does.
/// `claude_swap_accounts.rs` will call this for its own switch rows once it is ported.
#[allow(dead_code)] // no caller until claude_swap_accounts.rs is ported
pub(crate) fn switch_claude_account(
    cx: &mut Context<SettingsView>,
    id: String,
    done: SharedString,
) {
    claude_run(
        cx,
        Some(ClaudeOp {
            action: ClaudeAction::Switch(id),
            done: Some(done),
        }),
    );
}

fn claude_run(cx: &mut Context<SettingsView>, op: Option<ClaudeOp>) {
    let started = CLAUDE_SECTION.with(|s| {
        let mut s = s.borrow_mut();
        s.loaded = true;
        let Some(op) = op.as_ref() else {
            return Some(None);
        };
        if s.busy {
            return None;
        }
        s.busy = true;
        s.error = None;
        s.message = None;
        if matches!(
            op.action,
            ClaudeAction::Add | ClaudeAction::Reauthenticate(_)
        ) {
            s.logging_in = true;
        }
        // A switch or an add opens a reconciliation generation (Tauri refresh_after_claude_change);
        // the reload below completes it.
        let token: Option<ClaudeReconciliationToken> = match op.action {
            ClaudeAction::Switch(_) | ClaudeAction::Add => Some(s.reconcile.begin().0),
            _ => None,
        };
        Some(token)
    });
    let Some(token) = started else {
        return;
    };
    let acting = op.is_some();
    let done = op.as_ref().and_then(|o| o.done.clone());
    if acting {
        cx.notify();
    }
    let store_only = matches!(
        op.as_ref().map(|o| &o.action),
        Some(ClaudeAction::SaveCurrent | ClaudeAction::Remove(_))
    );
    let task = cx.background_executor().spawn(async move {
        let mut invalidate = false;
        let result = match op {
            Some(op) => op.action.run(&mut invalidate),
            None => Ok(()),
        };
        (result, invalidate)
    });
    let bg = cx.background_executor().clone();
    cx.spawn(async move |this, cx| {
        let (result, invalidate) = task.await;
        let applied = acting && result.is_ok();
        // On the app and before the usage loads, so the change counts at once, also
        // when Settings has closed.
        cx.update(|cx| {
            if invalidate && store_only {
                crate::credentials_changed(cx, ProviderId::Claude);
            } else if invalidate {
                crate::account_changed(cx, ProviderId::Claude);
            }
            if applied || invalidate {
                crate::tray::sync(cx);
                crate::settings_changed(cx);
            }
        });
        let listed = bg.spawn(async move { load_claude_rows_with_usage() }).await;
        CLAUDE_SECTION.with(|s| {
            let mut s = s.borrow_mut();
            s.busy = false;
            s.logging_in = false;
            if let Some(token) = token {
                let reload = listed.as_ref().map(|_| ()).map_err(Clone::clone);
                let outcome = claude_reconcile::result_from_steps(result.clone(), reload);
                s.reconcile.complete(token, outcome);
            }
            match result {
                Ok(()) => s.message = done,
                Err(e) => s.error = Some(e),
            }
            match listed {
                Ok(rows) => s.rows = rows,
                Err(e) => s.error = Some(e),
            }
        });
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

/// Runs on a background thread: the saved accounts with each one's usage.
fn load_claude_rows_with_usage() -> Result<Vec<ClaudeRow>, String> {
    load_claude_rows().map(|mut rows| {
        let mut usage = if Settings::load().claude_allow_reading_claude_code_credentials {
            fetch_claude_usage(&rows)
        } else {
            claude_credentials_off_usage(&rows)
        };
        for row in &mut rows {
            row.usage = usage.remove(&row.id);
        }
        rows
    })
}

/// Ordinals run 1..n in list order; a duplicate id keeps its first number.
fn claude_ordinals(rows: &[ClaudeRow]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for row in rows {
        if !map.contains_key(&row.id) {
            let next = map.len() + 1;
            map.insert(row.id.clone(), next);
        }
    }
    map
}

fn claude_name(row: &ClaudeRow, ordinal: Option<usize>, hide: bool, word: &str) -> String {
    if !hide {
        return row.email.trim().to_string();
    }
    match ordinal {
        Some(n) => format!("{word} {n}"),
        None => "••••".to_string(),
    }
}

fn claude_meta(row: &ClaudeRow, hide: bool) -> String {
    let org = match row.organization.as_deref() {
        Some(o) if !hide && !o.contains(row.email.as_str()) => Some(o),
        _ => None,
    };
    [org, row.plan.as_deref()]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Errors that mean the saved login must be refreshed; the same set the Tauri usage check flags.
fn claude_needs_auth(e: &codexbar::core::ProviderError) -> bool {
    use codexbar::core::ProviderError;
    matches!(
        e,
        ProviderError::AuthRequired
            | ProviderError::NoCookies
            | ProviderError::OAuthRevoked(_)
            | ProviderError::OAuthExpired(_)
    )
}

/// Fetches each account's quota windows on a short-lived current-thread runtime.
fn fetch_claude_usage(rows: &[ClaudeRow]) -> HashMap<String, ClaudeUsage> {
    let mut out = HashMap::new();
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return out;
    };
    for row in rows {
        let usage = match rt.block_on(claude_accounts::fetch_usage(&row.id)) {
            Ok(result) => {
                let windows = [Some(&result.usage.primary), result.usage.secondary.as_ref()]
                    .into_iter()
                    .flatten()
                    .filter(|w| !w.is_informational && w.used_percent.is_finite())
                    .map(|w| ClaudeWindow {
                        used: w.used_percent.clamp(0.0, 100.0),
                        minutes: w.window_minutes,
                    })
                    .collect();
                ClaudeUsage {
                    windows,
                    needs_auth: false,
                    failed: false,
                    error: None,
                }
            }
            Err(e) => ClaudeUsage {
                windows: Vec::new(),
                needs_auth: claude_needs_auth(&e),
                failed: !claude_needs_auth(&e),
                error: None,
            },
        };
        out.insert(row.id.clone(), usage);
    }
    out
}

/// Usage for every account when the credentials setting is off: no fetch runs, and each caption
/// says how to turn it on. Matches the Tauri get_claude_accounts_state gate.
fn claude_credentials_off_usage(rows: &[ClaudeRow]) -> HashMap<String, ClaudeUsage> {
    rows.iter()
        .map(|row| {
            let usage = ClaudeUsage {
                windows: Vec::new(),
                needs_auth: false,
                failed: false,
                error: Some(CLAUDE_CREDENTIALS_OFF),
            };
            (row.id.clone(), usage)
        })
        .collect()
}

/// Mirrors codex_accounts' format_window: "7d 25% used" or "2h 75% left".
fn claude_window_text(
    used: f64,
    minutes: Option<u32>,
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
    let span = match minutes.map(i64::from) {
        Some(m) if m > 0 && m % 1440 == 0 => format!("{}d ", m / 1440),
        Some(m) if m > 0 && m % 60 == 0 => format!("{}h ", m / 60),
        _ => String::new(),
    };
    format!("{span}{pct}")
}

impl SettingsView {
    /// The usage caption under an account's name.
    fn claude_usage_text(&self, row: &ClaudeRow) -> SharedString {
        let Some(usage) = row.usage.as_ref() else {
            return self.t(K::ClaudeSwapUsageUnavailable);
        };
        if let Some(error) = usage.error {
            return SharedString::from(error);
        }
        if usage.needs_auth {
            return self.t(K::ClaudeSignInAgainCheck);
        }
        if usage.failed {
            return self.t(K::ClaudeUsageCheckFailedRetry);
        }
        if usage.windows.is_empty() {
            return self.t(K::ClaudeSwapUsageUnavailable);
        }
        let shown = self.settings.show_as_used;
        let used_label = self.t(K::PanelUsedSuffix);
        let left_label = self.t(K::PanelLeftSuffix);
        usage
            .windows
            .iter()
            .map(|w| {
                claude_window_text(
                    w.used,
                    w.minutes,
                    shown,
                    used_label.trim(),
                    left_label.trim(),
                )
            })
            .collect::<Vec<_>>()
            .join(" · ")
            .into()
    }

    pub(crate) fn prov_claude_accounts(&self, _id: ProviderId, cx: &mut Context<Self>) -> Div {
        let hide = self.settings.hide_personal_info;
        if !CLAUDE_SECTION.with(|s| s.borrow().loaded) {
            claude_run(cx, None);
        }
        let (rows, busy, logging_in, error, message) = CLAUDE_SECTION.with(|s| {
            let s = s.borrow();
            (
                s.rows.clone(),
                s.busy,
                s.logging_in,
                s.error.clone(),
                s.message.clone(),
            )
        });
        let reconciling = CLAUDE_SECTION.with(|s| {
            s.borrow()
                .reconcile
                .snapshot()
                .is_some_and(|snap| snap.status == ClaudeReconciliationStatus::Pending)
        });
        let word = self.t(K::Account);
        let ordinals = claude_ordinals(&rows);

        let mut fields: Vec<AnyElement> = Vec::new();
        fields.push(section_caption(self.t(K::ClaudeAccountsHint)).into_any_element());
        if let Some(e) = error {
            fields.push(section_caption(e).into_any_element());
        }
        if let Some(m) = message {
            fields.push(section_caption(m).into_any_element());
        }
        if logging_in {
            fields.push(section_caption(self.t(K::ClaudeAccountsSigningIn)).into_any_element());
        }
        if rows.is_empty() {
            fields.push(section_caption(self.t(K::ClaudeAccountsEmpty)).into_any_element());
        }
        for (index, row) in rows.iter().enumerate() {
            let name = claude_name(row, ordinals.get(&row.id).copied(), hide, word.trim());
            let meta = claude_meta(row, hide);
            // Scope each card's child ids; the button ids repeat across cards.
            fields.push(
                self.claude_card(cx, row, name, meta, busy)
                    .id(("claude-card", index))
                    .into_any_element(),
            );
        }

        let mut actions = div().flex().flex_wrap().gap(px(6.0)).flex_none();
        actions = actions.child(self.claude_action(
            cx,
            "claude-add",
            self.t(K::CodexAccountsAddButton),
            true,
            !busy,
            ClaudeOp {
                action: ClaudeAction::Add,
                done: Some(self.t(K::ClaudeAccountsAdded)),
            },
        ));
        if logging_in {
            actions = actions.child(
                SettingsView::button(
                    "claude-cancel-login",
                    self.t(K::ClaudeAccountsCancelLogin),
                    false,
                )
                .on_press(cx.listener(|_this, _, _, _cx| claude_accounts::cancel_login())),
            );
        }
        fields.push(actions.into_any_element());
        // The reconciliation prompt: shown while a Claude switch reloads the list.
        if reconciling {
            fields.push(section_caption(self.t(K::ClaudeAccountsReconciling)).into_any_element());
        }

        SettingsView::group(Some(self.t(K::ClaudeAccountsTitle)), fields, None)
    }

    fn claude_card(
        &self,
        cx: &mut Context<Self>,
        row: &ClaudeRow,
        name: String,
        meta: String,
        busy: bool,
    ) -> Div {
        let mut card = div()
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
            );
        if row.is_active {
            card = card.child(section_caption(self.t(K::TokenAccountActive)));
        }
        if !meta.is_empty() {
            card = card.child(section_caption(meta));
        }
        card = card.child(section_caption(self.claude_usage_text(row)));

        let mut actions = div().flex().flex_wrap().gap(px(6.0)).flex_none();
        if row.usage.as_ref().is_some_and(|u| u.needs_auth) {
            actions = actions.child(self.claude_action(
                cx,
                "claude-reauthenticate",
                self.t(K::CodexAccountsReauthenticateButton),
                false,
                !busy,
                ClaudeOp {
                    action: ClaudeAction::Reauthenticate(row.id.clone()),
                    done: Some(self.t(K::ClaudeSwapReauthenticated)),
                },
            ));
        }
        if !row.is_active && row.is_saved {
            actions = actions.child(self.claude_action(
                cx,
                "claude-switch",
                self.t(K::CodexAccountsSwitchButton),
                true,
                !busy,
                ClaudeOp {
                    action: ClaudeAction::Switch(row.id.clone()),
                    done: Some(self.t(K::ClaudeAccountsSwitched)),
                },
            ));
        }
        if !row.is_saved {
            actions = actions.child(self.claude_action(
                cx,
                "claude-save-current",
                self.t(K::ClaudeAccountsSaveCurrent),
                false,
                !busy,
                ClaudeOp {
                    action: ClaudeAction::SaveCurrent,
                    done: None,
                },
            ));
        }
        if row.is_saved {
            actions = actions.child(self.claude_action(
                cx,
                "claude-remove",
                self.t(K::CodexAccountsRemoveButton),
                false,
                !busy,
                ClaudeOp {
                    action: ClaudeAction::Remove(row.id.clone()),
                    done: None,
                },
            ));
        }
        card.child(actions)
    }

    /// An enabled button runs `op`; a disabled one is drawn faded with no click handler.
    fn claude_action(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: SharedString,
        primary: bool,
        enabled: bool,
        op: ClaudeOp,
    ) -> AnyElement {
        let button = SettingsView::button(id, label, primary);
        if enabled {
            button
                .on_press(cx.listener(move |_this, _, _, cx| {
                    claude_run(cx, Some(op.clone()));
                }))
                .into_any_element()
        } else {
            button.opacity(0.5).into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn failed_switch_that_changed_standalone_credentials_invalidates_and_keeps_error() {
        let changed = Cell::new(false);
        let (result, credentials_changed) = apply_comparing_standalone_credentials(
            false,
            || Ok(changed.get()),
            || {
                changed.set(true);
                Err("original switch error".to_string())
            },
        );
        assert_eq!(result.as_ref().unwrap_err(), "original switch error");
        assert!(credentials_changed);
        assert!(switch_invalidation(&result, credentials_changed));
    }

    #[test]
    fn while_claude_codes_login_is_read_only_a_failed_change_counts() {
        let no_snapshot = || -> Result<(), String> { panic!("nothing to compare") };
        let (result, changed) = apply_comparing_standalone_credentials(true, no_snapshot, || {
            Err("identity update failed".to_string())
        });
        assert_eq!(result.unwrap_err(), "identity update failed");
        assert!(changed);

        let (result, changed) =
            apply_comparing_standalone_credentials(true, no_snapshot, || Ok(()));
        assert!(result.is_ok());
        assert!(!changed);
    }
}
