//! Tauri: apps/desktop-tauri/src/surfaces/settings/tokens/TokenAccountsPanel.tsx
//! and ClaudeConfigDirField.tsx. Ported: subtitle, error line, saved list (active
//! badge, dates, edit, reorder, set active, remove), edit form, add form, Claude
//! config directory (show, clear, choose with the native folder dialog), Copilot GitHub
//! device sign-in (Tauri run_copilot_device_login + LoginProgressNotice).
//! Cost memo: when the active account's Claude config directory mapping changes,
//! tok_persist clears usage_spend's Claude trend memo, as Tauri clears its in-process
//! cost memo (clear_costs_if_mapping_changed). The shared cost scanner already reads the
//! mapped directory through claude_projects_roots, so the rescan follows the mapping.
use super::*;
use crate::KeyboardFocus;
use gpui::{Entity, Focusable};
use std::cell::RefCell;

use codexbar::core::{
    AccountList, ProviderAccountData, TokenAccount, TokenAccountEditError, TokenAccountId,
    TokenAccountStore, TokenAccountSupport,
};
use codexbar::providers::account_lists_for;
use codexbar::providers::claude::cost_account::is_config_directory_available;
use codexbar::providers::copilot::CopilotApi;
use codexbar::providers::copilot::device_flow::CopilotDeviceFlow;
use codexbar::providers::copilot::login::{finish_device_login, start_device_login};
use codexbar::settings::TokenAccountActivation;

/// Row actions name the account by id: the CLI or another window can reorder or
/// remove accounts while the list is on screen.
#[derive(Clone, Copy)]
enum Act {
    Edit(TokenAccountId),
    CancelEdit,
    SaveEdit,
    Add,
    SetActive(TokenAccountId),
    /// The account and its new place in the list.
    Move(TokenAccountId, usize),
    Remove(TokenAccountId),
    ClearDir(TokenAccountId),
    ChooseDir(TokenAccountId),
    GithubLogin,
}

/// Copilot device sign-in progress (Tauri LoginPhase). The device code shown here is the
/// one the user types into GitHub; the polling device_code and the token are never kept.
#[derive(Clone, Default)]
enum GhPhase {
    #[default]
    Idle,
    Requesting,
    Waiting {
        uri: String,
        code: String,
    },
}

/// Draft state: the account being edited and the last error. Lives here because SettingsView has no fields for it.
/// Token text lives in the masked text boxes and is never rendered as text.
#[derive(Default, Clone)]
struct Drafts {
    provider: Option<&'static str>,
    edit_id: Option<String>,
    error: Option<String>,
}

thread_local! {
    static DRAFTS: RefCell<Drafts> = RefCell::new(Drafts::default());
    static GH: RefCell<GhPhase> = const { RefCell::new(GhPhase::Idle) };
}

fn tok_load(id: ProviderId) -> Result<ProviderAccountData, String> {
    TokenAccountStore::new()
        .load_provider(id)
        .map_err(|e| e.to_string())
}

/// The active account's `(id, token)`: the credential the next fetch sends.
fn active_credentials(data: &ProviderAccountData) -> Option<(String, String)> {
    data.active_account()
        .map(|account| (account.id.to_string(), account.token.clone()))
}

/// Loads, applies one change, saves. A failed load never saves, so unreadable
/// data is not overwritten. Returns true on success.
fn tok_persist(
    id: ProviderId,
    cx: &mut Context<SettingsView>,
    change: impl FnOnce(&mut ProviderAccountData) -> Result<(), String>,
) -> bool {
    let store = TokenAccountStore::new();
    let mut credentials_changed = false;
    let result = store
        .lock()
        .and_then(|accounts| Ok((accounts.load_provider(id)?, accounts)))
        .map_err(|e| e.to_string())
        .and_then(|(mut data, accounts)| {
            let active_before = active_credentials(&data);
            change(&mut data)?;
            credentials_changed = active_before != active_credentials(&data);
            accounts.save_provider(id, &data).map_err(|e| e.to_string())
        });
    let ok = result.is_ok();
    let error = result.err();
    DRAFTS.with(|d| d.borrow_mut().error = error);
    if ok {
        let has_overview_rows = account_lists_for(id).contains(&AccountList::ClaudeTokens);
        crate::tray::sync(cx);
        crate::settings_changed(cx);
        if credentials_changed {
            crate::credentials_changed(cx, id);
        } else if has_overview_rows {
            crate::token_accounts_edited(cx, id);
        }
    }
    cx.notify();
    ok
}

/// The saved account `account_id` names, or why it is gone.
fn tok_find(
    data: &mut ProviderAccountData,
    account_id: TokenAccountId,
) -> Result<&mut TokenAccount, String> {
    data.accounts
        .iter_mut()
        .find(|account| account.id == account_id)
        .ok_or_else(|| TokenAccountEditError::NotFound.to_string())
}

/// Key of one token-account text box: `tok:<provider>:<name>`.
fn tok_box_key(id: ProviderId, name: &str) -> String {
    format!("tok:{}:{name}", id.cli_name())
}

/// Enter in a token-account box runs the row's action; there is no window there.
fn tok_submit(
    id: ProviderId,
    act: Act,
) -> impl Fn(&mut SettingsView, String, &mut Context<SettingsView>) + 'static {
    move |this, _text, cx| this.tok_run(id, act, None, cx)
}

/// Tauri ClaudeConfigDirField: native folder dialog, then set_token_account_claude_config_dir
/// (normalize, save). Cancel leaves the mapping alone.
fn tok_choose_dir(id: ProviderId, account_id: TokenAccountId, cx: &mut Context<SettingsView>) {
    let rx = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
    });
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(paths))) = rx.await else {
            return;
        };
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let picked = path.to_string_lossy().to_string();
        this.update(cx, |_this, cx| {
            tok_persist(id, cx, move |data| {
                let dir = codexbar::providers::claude::cost_account::normalize_config_directory(
                    Some(&picked),
                )?;
                tok_find(data, account_id)?.claude_config_directory = dir;
                Ok(())
            });
        })
        .ok();
    })
    .detach();
}

fn gh_runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

/// Tauri run_copilot_device_login: request a device code, copy it, show it with the
/// verification page, open the browser, then poll until GitHub approves and save the
/// account. One runtime carries the flow's HTTP client through both steps.
pub(crate) fn tok_github_login(cx: &mut Context<SettingsView>) {
    if GH.with(|g| !matches!(*g.borrow(), GhPhase::Idle)) {
        return;
    }
    GH.with(|g| *g.borrow_mut() = GhPhase::Requesting);
    DRAFTS.with(|d| d.borrow_mut().error = None);
    let bg = cx.background_executor().clone();
    let start = bg.spawn(async move {
        let rt = gh_runtime()?;
        let flow = CopilotDeviceFlow::new();
        let device = rt
            .block_on(start_device_login(&flow))
            .map_err(|e| e.to_string())?;
        Ok::<_, String>((rt, flow, device))
    });
    cx.spawn(async move |this, cx| {
        let (rt, flow, device) = match start.await {
            Ok(started) => started,
            Err(e) => {
                gh_finish(Some(e));
                this.update(cx, |_, cx| cx.notify()).ok();
                return;
            }
        };
        let shown = this.update(cx, |_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(device.user_code.clone()));
            GH.with(|g| {
                *g.borrow_mut() = GhPhase::Waiting {
                    uri: device.verification_uri.clone(),
                    code: device.user_code.clone(),
                }
            });
            cx.open_url(device.verification_url_to_open());
            cx.notify();
        });
        if shown.is_err() {
            gh_finish(None);
            return;
        }
        let result = bg
            .spawn(async move {
                let api = CopilotApi::new();
                let store = TokenAccountStore::new();
                let result = rt
                    .block_on(finish_device_login(&flow, &api, &store, &device))
                    .map(|_| ())
                    .map_err(|e| e.to_string());
                drop(rt);
                result
            })
            .await;
        let ok = result.is_ok();
        gh_finish(result.err());
        if ok {
            // On the app, so the sign-in counts when Settings has closed.
            cx.update(|cx| {
                crate::account_changed(cx, ProviderId::Copilot);
                crate::tray::sync(cx);
                crate::settings_changed(cx);
            });
        }
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

fn gh_finish(error: Option<String>) {
    GH.with(|g| *g.borrow_mut() = GhPhase::Idle);
    if error.is_some() {
        DRAFTS.with(|d| d.borrow_mut().error = error);
    }
}

fn tok_heading(text: SharedString) -> AnyElement {
    div()
        .pt(px(12.0))
        .text_size(px(12.0))
        .font_weight(FontWeight(600.0))
        .text_color(rgb(crate::theme::current().text_2))
        .child(text)
        .into_any_element()
}

fn tok_badge(text: SharedString, warn: bool) -> AnyElement {
    let b = div()
        .px(px(6.0))
        .py(px(1.0))
        .rounded(px(4.0))
        .text_size(px(11.0))
        .child(text);
    if warn {
        b.bg(gpui::rgba(0xff453a26))
            .text_color(rgb(crate::theme::current().error_row))
            .into_any_element()
    } else {
        b.bg(gpui::rgba(0x0a84ff26))
            .text_color(rgb(crate::theme::current().accent))
            .into_any_element()
    }
}

/// Mirrors the parent button styles; dimmed when not `enabled`. The caller adds the press.
pub(super) fn account_button(
    key: (&'static str, usize),
    label: SharedString,
    primary: bool,
    enabled: bool,
) -> gpui::Stateful<Div> {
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
    if !enabled {
        return base.opacity(0.45);
    }
    if primary {
        base.hover(|s| s.bg(gpui::rgba(0x0a84ff40)))
    } else {
        base.hover(|s| s.bg(white(0.10)))
    }
}

/// act == None renders disabled (no click, dimmed).
fn tok_button(
    key: (&'static str, usize),
    label: SharedString,
    primary: bool,
    pid: ProviderId,
    act: Option<Act>,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let base = account_button(key, label, primary, act.is_some());
    let Some(act) = act else {
        return base.into_any_element();
    };
    base.on_press(
        cx.listener(move |this, _ev, window, cx| this.tok_run(pid, act, Some(window), cx)),
    )
    .into_any_element()
}

impl SettingsView {
    /// One token-account text box, keyed `tok:<provider>:<name>`. Token boxes are masked.
    fn tok_box(
        &self,
        id: ProviderId,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Entity<crate::text_input::TextInput> {
        let masked = name.ends_with("token");
        let act = if name.starts_with("add") {
            Act::Add
        } else {
            Act::SaveEdit
        };
        let placeholder = if masked {
            let p = TokenAccountSupport::for_provider(id)
                .map(|s| s.placeholder)
                .unwrap_or_default();
            SharedString::from(p)
        } else {
            self.t(K::TokenAccountLabelPlaceholder)
        };
        self.prov_field(
            &tok_box_key(id, name),
            placeholder,
            masked,
            String::new,
            tok_submit(id, act),
            cx,
        )
    }

    /// Clears the edit form: its account id and both boxes.
    fn tok_clear_edit(&self, id: ProviderId, cx: &mut Context<Self>) {
        DRAFTS.with(|d| d.borrow_mut().edit_id = None);
        self.prov_field_clear(&tok_box_key(id, "edit-label"), cx);
        self.prov_field_clear(&tok_box_key(id, "edit-token"), cx);
    }

    /// Makes the just-selected account the active login. The saved files
    /// decide: `self.settings` can hold a choice that never reached the file or
    /// miss one the CLI made, and another account may be selected by now.
    pub(crate) fn tok_activate(
        &mut self,
        id: ProviderId,
        account_id: TokenAccountId,
        cx: &mut Context<Self>,
    ) {
        // Held until the settings are saved, so the selection can't change first.
        let accounts = match TokenAccountStore::new().lock() {
            Ok(accounts) => accounts,
            Err(e) => {
                DRAFTS.with(|d| d.borrow_mut().error = Some(e.to_string()));
                return;
            }
        };
        let saved = Settings::load();
        let mut activated = saved.clone();
        let mut error = None;
        match activated.activate_if_selected(&accounts, id, account_id) {
            Ok(TokenAccountActivation::SwitchedToManual) => self.update(cx, |s| {
                error = s
                    .activate_if_selected(&accounts, id, account_id)
                    .err()
                    .map(|e| e.to_string());
            }),
            // Nothing to save, so only show what the file says.
            Ok(TokenAccountActivation::Unchanged) => self.settings = saved,
            Ok(TokenAccountActivation::SelectionChanged) => {
                self.settings = saved;
                error = Some(self.t(K::TokenAccountSelectionChanged).to_string());
            }
            Err(e) => error = Some(e.to_string()),
        }
        if error.is_some() {
            DRAFTS.with(|d| d.borrow_mut().error = error);
        }
    }

    #[cfg(test)]
    pub(crate) fn tok_error() -> Option<String> {
        DRAFTS.with(|d| d.borrow().error.clone())
    }

    #[cfg(test)]
    pub(crate) fn tok_set_active(
        &mut self,
        id: ProviderId,
        account_id: TokenAccountId,
        cx: &mut Context<Self>,
    ) {
        self.tok_run(id, Act::SetActive(account_id), None, cx);
    }

    fn tok_run(
        &mut self,
        id: ProviderId,
        act: Act,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match act {
            Act::Edit(account_id) => match tok_load(id) {
                Ok(data) => {
                    if let Some(acc) = data.accounts.iter().find(|a| a.id == account_id) {
                        let (aid, label) = (acc.id.to_string(), acc.label.clone());
                        DRAFTS.with(|d| {
                            let mut d = d.borrow_mut();
                            d.edit_id = Some(aid);
                            d.error = None;
                        });
                        self.prov_field_clear(&tok_box_key(id, "edit-token"), cx);
                        let label_box = self.tok_box(id, "edit-label", cx);
                        label_box.update(cx, |text, cx| text.set_text(label, cx));
                        if let Some(window) = window {
                            let handle = label_box.read(cx).focus_handle(cx);
                            window.focus(&handle, cx);
                        }
                    }
                }
                Err(e) => DRAFTS.with(|d| d.borrow_mut().error = Some(e)),
            },
            Act::CancelEdit => self.tok_clear_edit(id, cx),
            Act::SaveEdit => {
                let aid = DRAFTS.with(|d| d.borrow().edit_id.clone());
                let label = self
                    .prov_field_text(&tok_box_key(id, "edit-label"), cx)
                    .trim()
                    .to_string();
                let token = self
                    .prov_field_text(&tok_box_key(id, "edit-token"), cx)
                    .trim()
                    .to_string();
                if let Some(aid) = aid
                    && !label.is_empty()
                {
                    // A blank token keeps the saved credential.
                    let token = (!token.is_empty()).then_some(token);
                    if tok_persist(id, cx, move |data| {
                        let uid = data
                            .accounts
                            .iter()
                            .find(|a| a.id.to_string() == aid)
                            .map(|a| a.id)
                            .ok_or_else(|| TokenAccountEditError::NotFound.to_string())?;
                        data.update_account(uid, Some(label.as_str()), token.as_deref())
                            .map_err(|e| e.to_string())
                    }) {
                        self.tok_clear_edit(id, cx);
                    }
                }
            }
            Act::Add => {
                let label = self
                    .prov_field_text(&tok_box_key(id, "add-label"), cx)
                    .trim()
                    .to_string();
                let token = self
                    .prov_field_text(&tok_box_key(id, "add-token"), cx)
                    .trim()
                    .to_string();
                if !label.is_empty() && !token.is_empty() {
                    let mut first_account = None;
                    if tok_persist(id, cx, |data| {
                        let account = TokenAccount::new(label, token);
                        first_account = data.accounts.is_empty().then_some(account.id);
                        data.add_account(account);
                        Ok(())
                    }) {
                        self.prov_field_clear(&tok_box_key(id, "add-label"), cx);
                        self.prov_field_clear(&tok_box_key(id, "add-token"), cx);
                        if let Some(account_id) = first_account {
                            self.tok_activate(id, account_id, cx);
                        }
                    }
                }
            }
            Act::SetActive(account_id) => {
                if tok_persist(id, cx, move |data| {
                    data.set_active_by_id(account_id)
                        .then_some(())
                        .ok_or_else(|| TokenAccountEditError::NotFound.to_string())
                }) {
                    self.tok_activate(id, account_id, cx);
                }
            }
            Act::Move(account_id, to) => {
                tok_persist(id, cx, move |data| {
                    data.move_account(account_id, to).map_err(|e| e.to_string())
                });
            }
            Act::Remove(account_id) => {
                // Removing any row cancels an open edit.
                self.tok_clear_edit(id, cx);
                tok_persist(id, cx, move |data| {
                    data.remove_account(account_id)
                        .map(|_| ())
                        .ok_or_else(|| TokenAccountEditError::NotFound.to_string())
                });
            }
            Act::ClearDir(account_id) => {
                tok_persist(id, cx, move |data| {
                    tok_find(data, account_id)?.claude_config_directory = None;
                    Ok(())
                });
            }
            Act::ChooseDir(account_id) => tok_choose_dir(id, account_id, cx),
            Act::GithubLogin => tok_github_login(cx),
        }
        cx.notify();
    }

    pub(crate) fn prov_token_accounts(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let Some(support) = TokenAccountSupport::for_provider(id) else {
            return div().hidden();
        };
        let key = id.cli_name();
        // Drafts belong to one provider; switching providers clears them.
        let drafts = DRAFTS.with(|d| {
            let mut d = d.borrow_mut();
            if d.provider != Some(key) {
                *d = Drafts {
                    provider: Some(key),
                    ..Drafts::default()
                };
            }
            d.clone()
        });
        let (data, load_err) = match tok_load(id) {
            Ok(data) => (data, None),
            Err(e) => (ProviderAccountData::new(), Some(e)),
        };
        let error = drafts.error.clone().or(load_err);

        let mut fields: Vec<AnyElement> = Vec::new();
        if !support.subtitle.is_empty() {
            fields.push(
                div()
                    .py(px(10.0))
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(support.subtitle)
                    .into_any_element(),
            );
        }
        if let Some(msg) = error {
            fields.push(
                div()
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().error_row))
                    .child(SharedString::from(msg))
                    .into_any_element(),
            );
        }

        fields.push(tok_heading(self.t(K::SectionSavedAccounts)));
        if data.accounts.is_empty() {
            fields.push(
                div()
                    .py(px(10.0))
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::TokenAccountEmpty))
                    .into_any_element(),
            );
        }
        let active_index = data.clamped_active_index();
        // After a failed save the window holds a choice the file does not.
        let saved = self.save_error.is_some().then(Settings::load);
        let settings = saved.as_ref().unwrap_or(&self.settings);
        let last = data.accounts.len().saturating_sub(1);
        for (i, acc) in data.accounts.iter().enumerate() {
            fields.push(self.tok_account_row(
                id,
                i,
                acc,
                i == active_index && !settings.token_account_is_inactive(id, acc),
                i == last,
                &drafts,
                cx,
            ));
        }

        fields.push(tok_heading(self.t(K::SectionAddAccount)));
        if matches!(id, ProviderId::Copilot) {
            let phase = GH.with(|g| g.borrow().clone());
            let idle = matches!(phase, GhPhase::Idle);
            fields.push(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(6.0))
                    .child(tok_button(
                        ("tok-gh", 0),
                        self.t(K::TokenAccountGithubLoginButton),
                        false,
                        id,
                        idle.then_some(Act::GithubLogin),
                        cx,
                    ))
                    .into_any_element(),
            );
            if let Some(notice) = self.tok_login_notice(&phase) {
                fields.push(notice);
            }
        }
        let add_label = self.tok_box(id, "add-label", cx);
        let add_token = self.tok_box(id, "add-token", cx);
        let add_ok = !add_label.read(cx).text().trim().is_empty()
            && !add_token.read(cx).text().trim().is_empty();
        fields.push(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .py(px(10.0))
                .child(add_label)
                .child(add_token)
                .child(div().flex().justify_end().child(tok_button(
                    ("tok-add", 0),
                    self.t(K::TokenAccountAddButton),
                    true,
                    id,
                    add_ok.then_some(Act::Add),
                    cx,
                )))
                .into_any_element(),
        );

        Self::group(Some(self.t(K::SectionTokenAccounts)), fields, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn tok_account_row(
        &self,
        id: ProviderId,
        i: usize,
        acc: &TokenAccount,
        is_active: bool,
        is_last: bool,
        d: &Drafts,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let aid = acc.id.to_string();
        let is_editing = d.edit_id.as_deref() == Some(aid.as_str());

        let mut title = div().flex().items_center().gap(px(8.0)).child(
            div()
                .font_weight(FontWeight(600.0))
                .child(SharedString::from(acc.label.clone())),
        );
        if is_active {
            title = title.child(tok_badge(self.t(K::TokenAccountActive), false));
        }

        let mut meta = format!(
            "{} {}",
            &*self.t(K::TokenAccountAddedPrefix),
            acc.added_at_datetime()
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
        );
        if let Some(used) = acc.last_used_datetime() {
            meta.push_str(&format!(
                " · {} {}",
                &*self.t(K::TokenAccountUsedPrefix),
                used.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M")
            ));
        }

        let buttons = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_wrap()
            .child(tok_button(
                ("tok-edit", i),
                self.t(K::TokenAccountEdit),
                false,
                id,
                (!is_editing).then_some(Act::Edit(acc.id)),
                cx,
            ))
            .child(tok_button(
                ("tok-up", i),
                SharedString::from("↑"),
                false,
                id,
                (i > 0).then(|| Act::Move(acc.id, i - 1)),
                cx,
            ))
            .child(tok_button(
                ("tok-down", i),
                SharedString::from("↓"),
                false,
                id,
                (!is_last).then(|| Act::Move(acc.id, i + 1)),
                cx,
            ))
            .child(tok_button(
                ("tok-active", i),
                self.t(K::TokenAccountSetActive),
                false,
                id,
                Some(Act::SetActive(acc.id)),
                cx,
            ))
            .child(tok_button(
                ("tok-remove", i),
                self.t(K::TokenAccountRemove),
                false,
                id,
                Some(Act::Remove(acc.id)),
                cx,
            ));

        let mut row = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .py(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .flex_wrap()
                    .child(title)
                    .child(buttons),
            )
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(SharedString::from(meta)),
            );
        if matches!(id, ProviderId::Claude) {
            row = row.child(self.tok_claude_dir(id, i, acc, cx));
        }
        if is_editing {
            row = row.child(self.tok_edit_form(id, cx));
        }
        row.into_any_element()
    }

    fn tok_edit_form(&self, id: ProviderId, cx: &mut Context<Self>) -> AnyElement {
        let label = self.tok_box(id, "edit-label", cx);
        let token = self.tok_box(id, "edit-token", cx);
        let save_ok = !label.read(cx).text().trim().is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(6.0))
            .pl(px(12.0))
            .child(label)
            .child(token)
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::TokenAccountEditKeepCredentialHint)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(tok_button(
                        ("tok-cancel", 0),
                        self.t(K::TokenAccountEditCancel),
                        false,
                        id,
                        Some(Act::CancelEdit),
                        cx,
                    ))
                    .child(tok_button(
                        ("tok-save", 0),
                        self.t(K::TokenAccountEditSave),
                        true,
                        id,
                        save_ok.then_some(Act::SaveEdit),
                        cx,
                    )),
            )
            .into_any_element()
    }

    /// Claude config directory: shows the path, the unavailable badge and Clear.
    /// Choose opens the native folder dialog.
    fn tok_claude_dir(
        &self,
        id: ProviderId,
        i: usize,
        acc: &TokenAccount,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.0))
            .text_color(rgb(crate::theme::current().text_2))
            .child(self.t(K::TokenAccountClaudeConfigDirLabel));
        if let Some(dir) = acc.claude_config_directory.as_deref() {
            line = line.child(
                div()
                    .text_color(rgb(crate::theme::current().text))
                    .child(SharedString::from(dir.to_string())),
            );
            if !is_config_directory_available(dir) {
                line = line.child(tok_badge(
                    self.t(K::TokenAccountClaudeConfigDirUnavailable),
                    true,
                ));
            }
            line = line.child(tok_button(
                ("tok-cfgclear", i),
                self.t(K::TokenAccountClaudeConfigDirClear),
                false,
                id,
                Some(Act::ClearDir(acc.id)),
                cx,
            ));
        }
        line = line.child(tok_button(
            ("tok-cfgchoose", i),
            self.t(K::TokenAccountClaudeConfigDirChoose),
            false,
            id,
            Some(Act::ChooseDir(acc.id)),
            cx,
        ));
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(line)
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::TokenAccountClaudeConfigDirHelp)),
            )
            .into_any_element()
    }

    /// Tauri LoginProgressNotice: the phase line, then for a device code the code (copied
    /// to the clipboard), where to enter it, the waiting line and a Copy code button.
    fn tok_login_notice(&self, phase: &GhPhase) -> Option<AnyElement> {
        let line = |text: SharedString| {
            div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text_2))
                .child(text)
        };
        match phase {
            GhPhase::Idle => None,
            GhPhase::Requesting => Some(line(self.t(K::LoginPhaseRequesting)).into_any_element()),
            GhPhase::Waiting { uri, code } => {
                let lang = self.lang();
                let copy_code = code.clone();
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .py(px(4.0))
                        .child(line(self.t(K::LoginPhaseWaitingBrowser)))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(line(
                                    format_locale(
                                        lang,
                                        K::CopilotDeviceCodeCopied,
                                        &[code.as_str()],
                                    )
                                    .into(),
                                ))
                                .child(
                                    Self::button("tok-gh-copy", self.t(K::CopilotCopyCode), false)
                                        .on_press(move |_, _, cx| {
                                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                                copy_code.clone(),
                                            ))
                                        }),
                                ),
                        )
                        .child(line(
                            format_locale(lang, K::CopilotDeviceCodeVerifyAt, &[uri.as_str()])
                                .into(),
                        ))
                        .child(line(self.t(K::CopilotDeviceCodeWaiting)))
                        .into_any_element(),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::active_credentials;
    use codexbar::core::{ProviderAccountData, TokenAccount};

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
