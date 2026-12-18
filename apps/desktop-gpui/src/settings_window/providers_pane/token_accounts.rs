//! Tauri: apps/desktop-tauri/src/surfaces/settings/tokens/TokenAccountsPanel.tsx
//! and ClaudeConfigDirField.tsx. Ported: subtitle, error line, saved list (active
//! badge, dates, edit, reorder, set active, remove), edit form, add form, Claude
//! config directory (show, clear, choose with the native folder dialog), Copilot GitHub
//! device sign-in (Tauri run_copilot_device_login + LoginProgressNotice). Not ported: the
//! Claude cost-cache reset Tauri runs when a config directory mapping changes.
use super::*;
use std::cell::RefCell;

use codexbar::core::{
    ProviderAccountData, TokenAccount, TokenAccountEditError, TokenAccountStore,
    TokenAccountSupport,
};
use codexbar::providers::claude::cost_account::is_config_directory_available;
use codexbar::providers::copilot::CopilotApi;
use codexbar::providers::copilot::device_flow::CopilotDeviceFlow;
use codexbar::providers::copilot::login::{finish_device_login, start_device_login};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    AddLabel,
    AddToken,
    EditLabel,
    EditToken,
}

#[derive(Clone, Copy)]
enum Act {
    Edit(usize),
    CancelEdit,
    SaveEdit,
    Add,
    SetActive(usize),
    Move(usize, usize),
    Remove(usize),
    ClearDir(usize),
    ChooseDir(usize),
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

#[derive(Clone)]
struct Handles {
    add_label: FocusHandle,
    add_token: FocusHandle,
    edit_label: FocusHandle,
    edit_token: FocusHandle,
}

impl Handles {
    fn get(&self, f: Field) -> &FocusHandle {
        match f {
            Field::AddLabel => &self.add_label,
            Field::AddToken => &self.add_token,
            Field::EditLabel => &self.edit_label,
            Field::EditToken => &self.edit_token,
        }
    }
}

/// Draft text and focus state. Lives here because SettingsView has no fields for it.
/// Token buffers are never rendered as text; only dots.
#[derive(Default, Clone)]
struct Drafts {
    provider: Option<&'static str>,
    add_label: String,
    add_token: String,
    edit_id: Option<String>,
    edit_label: String,
    edit_token: String,
    active: Option<Field>,
    error: Option<String>,
}

thread_local! {
    static DRAFTS: RefCell<Drafts> = RefCell::new(Drafts::default());
    static HANDLES: RefCell<Option<Handles>> = RefCell::new(None);
    static GH: RefCell<GhPhase> = RefCell::new(GhPhase::Idle);
}

fn tok_handles(cx: &mut App) -> Handles {
    let cached = HANDLES.with(|h| h.borrow().clone());
    if let Some(h) = cached {
        return h;
    }
    let h = Handles {
        add_label: cx.focus_handle(),
        add_token: cx.focus_handle(),
        edit_label: cx.focus_handle(),
        edit_token: cx.focus_handle(),
    };
    HANDLES.with(|slot| *slot.borrow_mut() = Some(h.clone()));
    h
}

fn tok_buf<R>(field: Field, f: impl FnOnce(&mut String) -> R) -> R {
    DRAFTS.with(|d| {
        let mut d = d.borrow_mut();
        let buf = match field {
            Field::AddLabel => &mut d.add_label,
            Field::AddToken => &mut d.add_token,
            Field::EditLabel => &mut d.edit_label,
            Field::EditToken => &mut d.edit_token,
        };
        f(buf)
    })
}

fn tok_clear_edit() {
    DRAFTS.with(|d| {
        let mut d = d.borrow_mut();
        d.edit_id = None;
        d.edit_label.clear();
        d.edit_token.clear();
    });
}

/// Returns true when the key was consumed. Paste takes the first clipboard line only.
fn tok_key(field: Field, ev: &KeyDownEvent, cx: &mut App) -> bool {
    let k = &ev.keystroke;
    if (k.modifiers.control || k.modifiers.platform) && k.key == "v" {
        let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return false;
        };
        let line = t.lines().next().unwrap_or("").to_string();
        tok_buf(field, |s| s.push_str(&line));
        return true;
    }
    if k.modifiers.control || k.modifiers.platform {
        return false;
    }
    match k.key.as_str() {
        "escape" => {
            tok_buf(field, |s| s.clear());
            true
        }
        "backspace" => {
            tok_buf(field, |s| {
                s.pop();
            });
            true
        }
        _ => match &k.key_char {
            Some(c) if !c.chars().any(char::is_control) => {
                tok_buf(field, |s| s.push_str(c));
                true
            }
            _ => false,
        },
    }
}

fn tok_focus_field(field: Field, window: &mut Window, cx: &mut Context<SettingsView>) {
    DRAFTS.with(|d| d.borrow_mut().active = Some(field));
    let handles = tok_handles(cx);
    window.focus(handles.get(field), cx);
    cx.notify();
}

fn tok_load(id: ProviderId) -> Result<ProviderAccountData, String> {
    TokenAccountStore::new()
        .load_provider(id)
        .map_err(|e| e.to_string())
}

/// Loads, applies one change, saves. A failed load never saves, so unreadable
/// data is not overwritten. Returns true on success.
fn tok_persist(
    id: ProviderId,
    cx: &mut Context<SettingsView>,
    change: impl FnOnce(&mut ProviderAccountData) -> Result<(), String>,
) -> bool {
    let store = TokenAccountStore::new();
    let result = store
        .load_provider(id)
        .map_err(|e| e.to_string())
        .and_then(|mut data| {
            change(&mut data)?;
            store.save_provider(id, &data).map_err(|e| e.to_string())
        });
    let ok = result.is_ok();
    let error = result.err();
    DRAFTS.with(|d| d.borrow_mut().error = error);
    if ok {
        crate::tray::sync(cx);
        crate::settings_changed(cx);
    }
    cx.notify();
    ok
}

fn tok_run(id: ProviderId, act: Act, window: &mut Window, cx: &mut Context<SettingsView>) {
    match act {
        Act::Edit(i) => match tok_load(id) {
            Ok(data) => {
                if let Some(acc) = data.accounts.get(i) {
                    let (aid, label) = (acc.id.to_string(), acc.label.clone());
                    DRAFTS.with(|d| {
                        let mut d = d.borrow_mut();
                        d.edit_id = Some(aid);
                        d.edit_label = label;
                        d.edit_token.clear();
                        d.error = None;
                    });
                    tok_focus_field(Field::EditLabel, window, cx);
                }
            }
            Err(e) => DRAFTS.with(|d| d.borrow_mut().error = Some(e)),
        },
        Act::CancelEdit => tok_clear_edit(),
        Act::SaveEdit => {
            let (aid, label, token) = DRAFTS.with(|d| {
                let d = d.borrow();
                (
                    d.edit_id.clone(),
                    d.edit_label.trim().to_string(),
                    d.edit_token.trim().to_string(),
                )
            });
            if let Some(aid) = aid {
                if !label.is_empty() {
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
                        tok_clear_edit();
                    }
                }
            }
        }
        Act::Add => {
            let (label, token) = DRAFTS.with(|d| {
                let d = d.borrow();
                (
                    d.add_label.trim().to_string(),
                    d.add_token.trim().to_string(),
                )
            });
            if !label.is_empty()
                && !token.is_empty()
                && tok_persist(id, cx, move |data| {
                    data.add_account(TokenAccount::new(label, token));
                    Ok(())
                })
            {
                DRAFTS.with(|d| {
                    let mut d = d.borrow_mut();
                    d.add_label.clear();
                    d.add_token.clear();
                });
            }
        }
        Act::SetActive(i) => {
            tok_persist(id, cx, move |data| {
                if i < data.accounts.len() {
                    data.set_active(i);
                    Ok(())
                } else {
                    Err(TokenAccountEditError::OutOfRange.to_string())
                }
            });
        }
        Act::Move(from, to) => {
            tok_persist(id, cx, move |data| {
                let uid = data
                    .accounts
                    .get(from)
                    .map(|a| a.id)
                    .ok_or_else(|| TokenAccountEditError::OutOfRange.to_string())?;
                data.move_account(uid, to).map_err(|e| e.to_string())
            });
        }
        Act::Remove(i) => {
            // Removing any row cancels an open edit.
            tok_clear_edit();
            tok_persist(id, cx, move |data| {
                let uid = data
                    .accounts
                    .get(i)
                    .map(|a| a.id)
                    .ok_or_else(|| TokenAccountEditError::OutOfRange.to_string())?;
                data.remove_account(uid)
                    .map(|_| ())
                    .ok_or_else(|| TokenAccountEditError::NotFound.to_string())
            });
        }
        Act::ClearDir(i) => {
            tok_persist(id, cx, move |data| match data.accounts.get_mut(i) {
                Some(acc) => {
                    acc.claude_config_directory = None;
                    Ok(())
                }
                None => Err(TokenAccountEditError::OutOfRange.to_string()),
            });
        }
        Act::ChooseDir(i) => tok_choose_dir(id, i, cx),
        Act::GithubLogin => tok_github_login(cx),
    }
    cx.notify();
}

/// Tauri ClaudeConfigDirField: native folder dialog, then set_token_account_claude_config_dir
/// (normalize, save). Cancel leaves the mapping alone.
fn tok_choose_dir(id: ProviderId, i: usize, cx: &mut Context<SettingsView>) {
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
                match data.accounts.get_mut(i) {
                    Some(acc) => {
                        acc.claude_config_directory = dir;
                        Ok(())
                    }
                    None => Err(TokenAccountEditError::OutOfRange.to_string()),
                }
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
fn tok_github_login(cx: &mut Context<SettingsView>) {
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
        this.update(cx, |_, cx| {
            if ok {
                crate::tray::sync(cx);
                crate::settings_changed(cx);
            }
            cx.notify();
        })
        .ok();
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
        .text_color(rgb(TEXT_2))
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
            .text_color(rgb(ERROR))
            .into_any_element()
    } else {
        b.bg(gpui::rgba(0x0a84ff26))
            .text_color(rgb(ACCENT))
            .into_any_element()
    }
}

/// Mirrors the parent button styles. act == None renders disabled (no click, dimmed).
fn tok_button(
    key: (&'static str, usize),
    label: SharedString,
    primary: bool,
    pid: ProviderId,
    act: Option<Act>,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let base = div()
        .id(key)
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
        .child(label);
    let base = if primary {
        base.text_color(rgb(ACCENT))
            .bg(gpui::rgba(0x0a84ff26))
            .border_color(gpui::rgba(0x0a84ff4d))
    } else {
        base.text_color(rgb(TEXT))
            .bg(white(0.06))
            .border_color(white(0.10))
    };
    let Some(act) = act else {
        return base.opacity(0.45).into_any_element();
    };
    let el = if primary {
        base.hover(|s| s.bg(gpui::rgba(0x0a84ff40)))
    } else {
        base.hover(|s| s.bg(white(0.10)))
    };
    el.on_click(cx.listener(move |_this, _ev, window, cx| tok_run(pid, act, window, cx)))
        .into_any_element()
}

/// Text input: focus-tracked div, keys routed through on_key_down (as search_box does).
/// Token fields show dots only.
fn tok_input(
    field: Field,
    value: &str,
    placeholder: SharedString,
    masked: bool,
    handles: &Handles,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let active = DRAFTS.with(|d| d.borrow().active == Some(field));
    let shown = if masked {
        "•".repeat(value.chars().count().min(24))
    } else {
        value.to_string()
    };
    let body = if value.is_empty() && !active {
        div().text_color(rgb(TEXT_2)).child(placeholder)
    } else {
        let caret = if active { "|" } else { "" };
        div()
            .text_color(rgb(TEXT))
            .child(SharedString::from(format!("{}{}", shown, caret)))
    };
    div()
        .id(("tok-input", field as usize))
        .track_focus(handles.get(field))
        .flex_1()
        .min_w(px(0.0))
        .h(px(28.0))
        .px(px(8.0))
        .flex()
        .items_center()
        .overflow_hidden()
        .rounded(px(6.0))
        .bg(white(0.06))
        .border_1()
        .border_color(if active {
            rgb(ACCENT).into()
        } else {
            white(0.08)
        })
        .on_click(cx.listener(move |_this, _ev, window, cx| tok_focus_field(field, window, cx)))
        .on_key_down(cx.listener(move |_this, ev: &KeyDownEvent, _window, cx| {
            if tok_key(field, ev, cx) {
                cx.stop_propagation();
                cx.notify();
            }
        }))
        .child(body)
        .into_any_element()
}

impl SettingsView {
    pub(crate) fn prov_token_accounts(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let Some(support) = TokenAccountSupport::for_provider(id) else {
            return div();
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
        let handles = tok_handles(cx);
        let (data, load_err) = match tok_load(id) {
            Ok(data) => (data, None),
            Err(e) => (ProviderAccountData::new(), Some(e)),
        };
        let error = drafts.error.clone().or(load_err);
        let placeholder = SharedString::from(support.placeholder);

        let mut fields: Vec<AnyElement> = Vec::new();
        if !support.subtitle.is_empty() {
            fields.push(
                div()
                    .py(px(10.0))
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_2))
                    .child(support.subtitle)
                    .into_any_element(),
            );
        }
        if let Some(msg) = error {
            fields.push(
                div()
                    .py(px(8.0))
                    .text_size(px(12.0))
                    .text_color(rgb(ERROR))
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
                    .text_color(rgb(TEXT_2))
                    .child(self.t(K::TokenAccountEmpty))
                    .into_any_element(),
            );
        }
        let active_index = data.clamped_active_index();
        let last = data.accounts.len().saturating_sub(1);
        for (i, acc) in data.accounts.iter().enumerate() {
            fields.push(self.tok_account_row(
                id,
                i,
                acc,
                i == active_index,
                i == last,
                &drafts,
                &placeholder,
                &handles,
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
        let add_ok = !drafts.add_label.trim().is_empty() && !drafts.add_token.trim().is_empty();
        fields.push(
            div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .py(px(10.0))
                .child(tok_input(
                    Field::AddLabel,
                    &drafts.add_label,
                    self.t(K::TokenAccountLabelPlaceholder),
                    false,
                    &handles,
                    cx,
                ))
                .child(tok_input(
                    Field::AddToken,
                    &drafts.add_token,
                    placeholder.clone(),
                    true,
                    &handles,
                    cx,
                ))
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
        placeholder: &SharedString,
        handles: &Handles,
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
                (!is_editing).then(|| Act::Edit(i)),
                cx,
            ))
            .child(tok_button(
                ("tok-up", i),
                SharedString::from("↑"),
                false,
                id,
                (i > 0).then(|| Act::Move(i, i - 1)),
                cx,
            ))
            .child(tok_button(
                ("tok-down", i),
                SharedString::from("↓"),
                false,
                id,
                (!is_last).then(|| Act::Move(i, i + 1)),
                cx,
            ))
            .child(tok_button(
                ("tok-active", i),
                self.t(K::TokenAccountSetActive),
                false,
                id,
                Some(Act::SetActive(i)),
                cx,
            ))
            .child(tok_button(
                ("tok-remove", i),
                self.t(K::TokenAccountRemove),
                false,
                id,
                Some(Act::Remove(i)),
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
                    .text_color(rgb(TEXT_2))
                    .child(SharedString::from(meta)),
            );
        if matches!(id, ProviderId::Claude) {
            row = row.child(self.tok_claude_dir(id, i, acc.claude_config_directory.as_deref(), cx));
        }
        if is_editing {
            row = row.child(self.tok_edit_form(id, placeholder, d, handles, cx));
        }
        row.into_any_element()
    }

    fn tok_edit_form(
        &self,
        id: ProviderId,
        placeholder: &SharedString,
        d: &Drafts,
        handles: &Handles,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let save_ok = !d.edit_label.trim().is_empty();
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(6.0))
            .pl(px(12.0))
            .child(tok_input(
                Field::EditLabel,
                &d.edit_label,
                self.t(K::TokenAccountLabelPlaceholder),
                false,
                handles,
                cx,
            ))
            .child(tok_input(
                Field::EditToken,
                &d.edit_token,
                placeholder.clone(),
                true,
                handles,
                cx,
            ))
            .child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(TEXT_2))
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
        dir: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut line = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .text_size(px(12.0))
            .text_color(rgb(TEXT_2))
            .child(self.t(K::TokenAccountClaudeConfigDirLabel));
        if let Some(dir) = dir {
            line = line.child(
                div()
                    .text_color(rgb(TEXT))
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
                Some(Act::ClearDir(i)),
                cx,
            ));
        }
        line = line.child(tok_button(
            ("tok-cfgchoose", i),
            self.t(K::TokenAccountClaudeConfigDirChoose),
            false,
            id,
            Some(Act::ChooseDir(i)),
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
                    .text_color(rgb(TEXT_2))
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
                .text_color(rgb(TEXT_2))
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
                                        .on_click(move |_, _, cx| {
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
