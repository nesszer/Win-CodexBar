//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/credentials/GrokAccountsSection.tsx (147 lines).
use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

use codexbar::providers::grok::accounts::{self as grok_accounts, AccountManager};

const NOT_PORTED: &str = "Not ported to GPUI yet.";

#[derive(Clone)]
struct GrokRow {
    id: String,
    email: String,
    plan: Option<String>,
    is_active: bool,
    is_saved: bool,
}

#[derive(Clone)]
enum GrokAction {
    Switch(String),
    SaveCurrent,
    Remove(String),
    Add,
}

#[derive(Clone)]
struct GrokOp {
    action: GrokAction,
    done: Option<SharedString>,
}

#[derive(Default)]
struct GrokSection {
    loaded: bool,
    rows: Vec<GrokRow>,
    busy: bool,
    logging_in: bool,
    error: Option<String>,
    message: Option<SharedString>,
}

thread_local! {
    static GROK_SECTION: RefCell<GrokSection> = RefCell::new(GrokSection::default());
}

fn grok_caption(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(11.0))
        .text_color(rgb(TEXT_2))
        .child(text.into())
}

fn load_grok_rows() -> Result<Vec<GrokRow>, String> {
    let manager = AccountManager::new().map_err(|e| e.to_string())?;
    let accounts = manager.list().map_err(|e| e.to_string())?;
    Ok(accounts
        .into_iter()
        .map(|a| GrokRow {
            id: a.id,
            email: a.email,
            plan: a.plan,
            is_active: a.is_active,
            is_saved: a.is_saved,
        })
        .collect())
}

impl GrokAction {
    fn run(self) -> Result<(), String> {
        match self {
            GrokAction::Switch(id) => {
                let _guard = grok_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.switch(&id))
                    .map_err(|e| e.to_string())
            }
            GrokAction::SaveCurrent => {
                let _guard = grok_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.save_current())
                    .map_err(|e| e.to_string())
            }
            GrokAction::Remove(id) => {
                let _guard = grok_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.remove(&id))
                    .map_err(|e| e.to_string())
            }
            GrokAction::Add => {
                // save_login takes CREDENTIAL_OPERATION itself, so don't lock here.
                grok_accounts::cleanup_abandoned_logins().map_err(|e| e.to_string())?;
                grok_accounts::begin_login();
                let login = grok_accounts::login().map_err(|e| e.to_string())?;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                runtime
                    .block_on(grok_accounts::save_login(login))
                    .map_err(|e| e.to_string())
            }
        }
    }
}

fn grok_run(cx: &mut Context<SettingsView>, op: Option<GrokOp>) {
    let started = GROK_SECTION.with(|s| {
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
        if matches!(op.action, GrokAction::Add) {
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
        (result, load_grok_rows())
    });
    cx.spawn(async move |this, cx| {
        let (result, listed) = task.await;
        GROK_SECTION.with(|s| {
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

fn grok_ordinals(rows: &[GrokRow]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for row in rows {
        if !map.contains_key(&row.id) {
            let next = map.len() + 1;
            map.insert(row.id.clone(), next);
        }
    }
    map
}

fn grok_name(row: &GrokRow, ordinal: Option<usize>, hide: bool, word: &str) -> String {
    if !hide {
        return row.email.clone();
    }
    match ordinal {
        Some(n) => format!("{word} {n}"),
        None => "••••".to_string(),
    }
}

fn grok_meta(row: &GrokRow) -> String {
    row.plan.clone().unwrap_or_default()
}

impl SettingsView {
    pub(crate) fn prov_grok_accounts(&self, _id: ProviderId, cx: &mut Context<Self>) -> Div {
        let hide = self.settings.hide_personal_info;
        if !GROK_SECTION.with(|s| s.borrow().loaded) {
            grok_run(cx, None);
        }
        let (rows, busy, logging_in, error, message) = GROK_SECTION.with(|s| {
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
        let ordinals = grok_ordinals(&rows);

        let mut fields: Vec<AnyElement> = Vec::new();
        fields.push(grok_caption(self.t(K::GrokAccountsHint)).into_any_element());
        fields.push(grok_caption(self.t(K::GrokAccountsSourceHint)).into_any_element());
        if let Some(e) = error {
            fields.push(grok_caption(e).into_any_element());
        }
        if let Some(m) = message {
            fields.push(grok_caption(m).into_any_element());
        }
        if logging_in {
            fields.push(grok_caption(self.t(K::GrokAccountsSigningIn)).into_any_element());
        }
        if rows.is_empty() {
            fields.push(grok_caption(self.t(K::GrokAccountsEmpty)).into_any_element());
        }
        for (index, row) in rows.iter().enumerate() {
            let name = grok_name(row, ordinals.get(&row.id).copied(), hide, word.trim());
            let meta = grok_meta(row);
            // Scope each card's child ids; the button ids repeat across cards.
            fields.push(
                self.grok_card(cx, row, name, meta, busy)
                    .id(("grok-card", index))
                    .into_any_element(),
            );
        }

        let mut actions = div().flex().flex_wrap().gap(px(6.0)).flex_none();
        let retry = SettingsView::button("grok-retry", self.t(K::GrokUsageRetry), false);
        let retry = if busy {
            retry.opacity(0.5).into_any_element()
        } else {
            retry
                .on_click(cx.listener(|_this, _, _, cx| grok_run(cx, None)))
                .into_any_element()
        };
        actions = actions.child(retry);
        actions = actions.child(self.grok_action(
            cx,
            "grok-add",
            self.t(K::CodexAccountsAddButton),
            true,
            !busy,
            GrokOp {
                action: GrokAction::Add,
                done: Some(self.t(K::GrokAccountsAdded)),
            },
        ));
        if logging_in {
            actions = actions.child(
                SettingsView::button(
                    "grok-cancel-login",
                    self.t(K::GrokAccountsCancelLogin),
                    false,
                )
                .on_click(cx.listener(|_this, _, _, _cx| grok_accounts::cancel_login())),
            );
        }
        fields.push(actions.into_any_element());

        SettingsView::group(Some(self.t(K::GrokAccountsTitle)), fields, None)
    }

    fn grok_card(
        &self,
        cx: &mut Context<Self>,
        row: &GrokRow,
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
            card = card.child(grok_caption(self.t(K::TokenAccountActive)));
        }
        if !meta.is_empty() {
            card = card.child(grok_caption(meta));
        }
        // GrokAccountUsageDetails is Tauri-only for now.
        card = card.child(grok_caption("Usage: Not ported to GPUI yet.")); // TODO locale

        let mut actions = div().flex().flex_wrap().gap(px(6.0)).flex_none();
        // Usage status isn't fetched in GPUI, so "Sign in again" stays disabled.
        actions = actions.child(
            SettingsView::button(
                "grok-sign-in-again",
                self.t(K::GrokAccountsSignInAgain),
                true,
            )
            .opacity(0.5),
        );
        card = card.child(grok_caption(NOT_PORTED));
        if !row.is_active && row.is_saved {
            actions = actions.child(self.grok_action(
                cx,
                "grok-switch",
                self.t(K::CodexAccountsSwitchButton),
                true,
                !busy,
                GrokOp {
                    action: GrokAction::Switch(row.id.clone()),
                    done: Some(self.t(K::GrokAccountsSwitched)),
                },
            ));
        }
        if !row.is_saved {
            actions = actions.child(self.grok_action(
                cx,
                "grok-save-current",
                self.t(K::GrokAccountsSaveCurrent),
                false,
                !busy,
                GrokOp {
                    action: GrokAction::SaveCurrent,
                    done: None,
                },
            ));
        }
        if row.is_saved {
            // Tauri uses a danger style here; GPUI uses the secondary style for now.
            actions = actions.child(self.grok_action(
                cx,
                "grok-remove",
                self.t(K::CodexAccountsRemoveButton),
                false,
                !busy,
                GrokOp {
                    action: GrokAction::Remove(row.id.clone()),
                    done: None,
                },
            ));
        }
        card.child(actions)
    }

    fn grok_action(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: SharedString,
        primary: bool,
        enabled: bool,
        op: GrokOp,
    ) -> AnyElement {
        let button = SettingsView::button(id, label, primary);
        if enabled {
            button
                .on_click(cx.listener(move |_this, _, _, cx| grok_run(cx, Some(op.clone()))))
                .into_any_element()
        } else {
            button.opacity(0.5).into_any_element()
        }
    }
}
