//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/credentials/ClaudeAccountsSection.tsx (228 lines).
//! Partly ported. Live: the hint, the signing-in and empty states, each account's label (an
//! "Account N" ordinal or "••••" under hidePersonalInfo, never the email), the meta line (organization
//! and plan), and the actions Switch, Save current, Remove, Add and Cancel login. Those run on
//! codexbar's Claude account manager on a background thread, then the list reloads, as the Tauri
//! run() does. Not ported: the usage block, the reconciliation prompt, the needs-authentication flag
//! (Reauthenticate is listed, disabled and captioned) and the swap-accounts section (captioned).
use super::*;
use codexbar::providers::claude::accounts::{self as claude_accounts, AccountManager};
use std::cell::RefCell;
use std::collections::HashMap;

const NOT_PORTED: &str = "Not ported to GPUI yet.";

/// One saved or live Claude account, as the list shows it. Plain data, so it can cross threads.
#[derive(Clone)]
struct ClaudeRow {
    id: String,
    email: String,
    organization: Option<String>,
    plan: Option<String>,
    is_active: bool,
    is_saved: bool,
}

#[derive(Clone)]
enum ClaudeAction {
    Switch(String),
    SaveCurrent,
    Remove(String),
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
        .text_color(rgb(TEXT_2))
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
        })
        .collect())
}

impl ClaudeAction {
    /// Runs on a background thread. Mutations hold the credential lock, as the Tauri shell does.
    fn run(self) -> Result<(), String> {
        match self {
            ClaudeAction::Switch(id) => {
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                claude_accounts::require_cli_closed().map_err(err_text)?;
                AccountManager::new()
                    .and_then(|m| m.switch(&id))
                    .map_err(err_text)
            }
            ClaudeAction::SaveCurrent => {
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.save_current())
                    .map_err(err_text)
            }
            ClaudeAction::Remove(id) => {
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.remove(&id))
                    .map_err(err_text)
            }
            ClaudeAction::Add => {
                claude_accounts::begin_login();
                let login = claude_accounts::login().map_err(err_text)?;
                let _guard = claude_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.import(login))
                    .map_err(err_text)
            }
        }
    }
}

/// Runs one action (or only the reload when `op` is None) and then reloads the list.
fn claude_run(cx: &mut Context<SettingsView>, op: Option<ClaudeOp>) {
    let started = CLAUDE_SECTION.with(|s| {
        let mut s = s.borrow_mut();
        s.loaded = true;
        let Some(op) = op.as_ref() else {
            return true;
        };
        if s.busy {
            return false;
        }
        s.busy = true;
        s.error = None;
        s.message = None;
        if matches!(op.action, ClaudeAction::Add) {
            s.logging_in = true;
        }
        true
    });
    if !started {
        return;
    }
    let acting = op.is_some();
    let done = op.as_ref().and_then(|o| o.done.clone());
    if acting {
        cx.notify();
    }
    let task = cx.background_executor().spawn(async move {
        let result = match op {
            Some(op) => op.action.run(),
            None => Ok(()),
        };
        (result, load_claude_rows())
    });
    cx.spawn(async move |this, cx| {
        let (result, listed) = task.await;
        CLAUDE_SECTION.with(|s| {
            let mut s = s.borrow_mut();
            s.busy = false;
            s.logging_in = false;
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

impl SettingsView {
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
                .on_click(cx.listener(|_this, _, _, _cx| claude_accounts::cancel_login())),
            );
        }
        fields.push(actions.into_any_element());
        // ClaudeSwapAccountsSection is Tauri-only for now; the control is captioned, not hidden.
        fields.push(
            section_caption("Claude swap accounts. Not ported to GPUI yet.").into_any_element(),
        ); // TODO locale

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
                    .text_color(rgb(TEXT))
                    .child(name),
            );
        if row.is_active {
            card = card.child(section_caption(self.t(K::TokenAccountActive)));
        }
        if !meta.is_empty() {
            card = card.child(section_caption(meta));
        }
        // ClaudeAccountUsage is Tauri-only for now.
        card = card.child(section_caption("Usage: Not ported to GPUI yet.")); // TODO locale

        let mut actions = div().flex().flex_wrap().gap(px(6.0)).flex_none();
        // The needs-authentication flag is not in the GPUI backend, so this stays disabled.
        actions = actions.child(
            SettingsView::button(
                "claude-reauthenticate",
                self.t(K::CodexAccountsReauthenticateButton),
                false,
            )
            .opacity(0.5),
        );
        card = card.child(section_caption(NOT_PORTED));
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
                .on_click(cx.listener(move |_this, _, _, cx| {
                    claude_run(cx, Some(op.clone()));
                }))
                .into_any_element()
        } else {
            button.opacity(0.5).into_any_element()
        }
    }
}
