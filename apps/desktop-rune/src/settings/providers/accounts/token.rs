//! Providers pane: token accounts. Saved API-token or cookie accounts per provider, kept in
//! the token account store. Copilot's GitHub device login and the Claude config folder
//! picker need native dialogs or clipboard access, so they are not ported.
use chrono::Local;
use codexbar::claude_cost_account::is_config_directory_available;
use codexbar::core::{
    ProviderAccountData, ProviderId, TokenAccount, TokenAccountStore, TokenAccountSupport,
};
use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{Color, El, TextEdit, Tx, col, el, row, text};
use rune_kit::{Kit, TextInput};

use crate::settings::SettingsWin;
use crate::settings::ui;

/// Form drafts for one provider. The state resets when the selected provider changes.
pub struct TokenDrafts {
    provider: Option<ProviderId>,
    add_label: TextEdit,
    add_token: TextEdit,
    edit_index: Option<usize>,
    edit_label: TextEdit,
    edit_token: TextEdit,
    error: Option<String>,
}

impl Default for TokenDrafts {
    fn default() -> Self {
        Self {
            provider: None,
            add_label: TextEdit::default(),
            add_token: TextEdit::new("").secure(),
            edit_index: None,
            edit_label: TextEdit::default(),
            edit_token: TextEdit::new("").secure(),
            error: None,
        }
    }
}

#[derive(Clone)]
enum TokAct {
    Add,
    Save,
    Edit(usize),
    CancelEdit,
    SetActive(usize),
    MoveUp(usize),
    MoveDown(usize),
    Remove(usize),
    ClearDir(usize),
}

fn active(s: &SettingsWin) -> ProviderId {
    s.provider.unwrap_or(ProviderId::Codex)
}

fn drafts_mut(s: &mut SettingsWin) -> &mut TokenDrafts {
    let id = active(s);
    let drafts = &mut s.panes.providers.accounts.token;
    if drafts.provider != Some(id) {
        *drafts = TokenDrafts {
            provider: Some(id),
            ..TokenDrafts::default()
        };
    }
    drafts
}

fn add_label_text(s: &mut SettingsWin) -> &mut TextEdit {
    &mut drafts_mut(s).add_label
}

fn add_token_text(s: &mut SettingsWin) -> &mut TextEdit {
    &mut drafts_mut(s).add_token
}

fn edit_label_text(s: &mut SettingsWin) -> &mut TextEdit {
    &mut drafts_mut(s).edit_label
}

fn edit_token_text(s: &mut SettingsWin) -> &mut TextEdit {
    &mut drafts_mut(s).edit_token
}

fn submit_add(s: &mut SettingsWin, _tx: &mut Tx) {
    token_run(s, TokAct::Add);
}

fn submit_save(s: &mut SettingsWin, _tx: &mut Tx) {
    token_run(s, TokAct::Save);
}

fn load_data(id: ProviderId) -> Result<ProviderAccountData, String> {
    TokenAccountStore::new()
        .load_provider(id)
        .map_err(|error| error.to_string())
}

/// Applies `change` to the saved accounts of `id`. On success the tray and floatbar follow;
/// on failure the message lands in the form.
fn persist(
    s: &mut SettingsWin,
    id: ProviderId,
    change: impl FnOnce(&mut ProviderAccountData) -> Result<(), String>,
) -> bool {
    let store = TokenAccountStore::new();
    let outcome = store
        .load_provider(id)
        .map_err(|error| error.to_string())
        .and_then(|mut data| {
            change(&mut data)?;
            store
                .save_provider(id, &data)
                .map_err(|error| error.to_string())
        });
    match outcome {
        Ok(()) => {
            drafts_mut(s).error = None;
            crate::shell::settings_changed(&s.settings);
            true
        }
        Err(message) => {
            drafts_mut(s).error = Some(message);
            false
        }
    }
}

fn clear_edit(s: &mut SettingsWin) {
    let drafts = drafts_mut(s);
    drafts.edit_index = None;
    drafts.edit_label = TextEdit::default();
    drafts.edit_token = TextEdit::new("").secure();
}

fn token_run(s: &mut SettingsWin, act: TokAct) {
    let id = active(s);
    match act {
        TokAct::Add => {
            let drafts = drafts_mut(s);
            let label = drafts.add_label.text.trim().to_owned();
            let token = drafts.add_token.text.trim().to_owned();
            if label.is_empty() || token.is_empty() {
                return;
            }
            if persist(s, id, |data| {
                data.add_account(TokenAccount::new(label, token));
                Ok(())
            }) {
                let drafts = drafts_mut(s);
                drafts.add_label = TextEdit::default();
                drafts.add_token = TextEdit::new("").secure();
            }
        }
        TokAct::Edit(index) => {
            let label = load_data(id).ok().and_then(|data| {
                data.accounts
                    .get(index)
                    .map(|account| account.label.clone())
            });
            if let Some(label) = label {
                let drafts = drafts_mut(s);
                drafts.edit_index = Some(index);
                drafts.edit_label = TextEdit::new(label);
                drafts.edit_token = TextEdit::new("").secure();
            }
        }
        TokAct::CancelEdit => clear_edit(s),
        TokAct::Save => {
            let drafts = drafts_mut(s);
            let Some(index) = drafts.edit_index else {
                return;
            };
            let label = drafts.edit_label.text.trim().to_owned();
            let token = drafts.edit_token.text.trim().to_owned();
            if label.is_empty() {
                return;
            }
            let token = (!token.is_empty()).then_some(token);
            if persist(s, id, |data| {
                let Some(uid) = data.accounts.get(index).map(|account| account.id) else {
                    return Ok(());
                };
                data.update_account(uid, Some(&label), token.as_deref())
                    .map_err(|error| error.to_string())
            }) {
                clear_edit(s);
            }
        }
        TokAct::SetActive(index) => {
            persist(s, id, |data| {
                data.set_active(index);
                Ok(())
            });
        }
        TokAct::MoveUp(index) => move_row(s, id, index, index.saturating_sub(1)),
        TokAct::MoveDown(index) => move_row(s, id, index, index + 1),
        TokAct::Remove(index) => {
            if persist(s, id, |data| {
                if let Some(uid) = data.accounts.get(index).map(|account| account.id) {
                    data.remove_account(uid);
                }
                Ok(())
            }) {
                clear_edit(s);
            }
        }
        TokAct::ClearDir(index) => {
            persist(s, id, |data| {
                if let Some(account) = data.accounts.get_mut(index) {
                    account.claude_config_directory = None;
                }
                Ok(())
            });
        }
    }
}

fn move_row(s: &mut SettingsWin, id: ProviderId, index: usize, destination: usize) {
    if persist(s, id, |data| {
        let Some(uid) = data.accounts.get(index).map(|account| account.id) else {
            return Ok(());
        };
        data.move_account(uid, destination)
            .map_err(|error| error.to_string())
    }) {
        clear_edit(s);
    }
}

/// The token accounts group for provider `id`, shown only when the provider takes tokens.
pub fn token_group(s: &SettingsWin, id: ProviderId, support: &TokenAccountSupport, k: &Kit) -> El {
    let blank = TokenDrafts::default();
    let drafts = if s.panes.providers.accounts.token.provider == Some(id) {
        &s.panes.providers.accounts.token
    } else {
        &blank
    };
    let data = load_data(id);
    let mut fields = Vec::new();
    if !support.subtitle.is_empty() {
        fields.push(ui::note(support.subtitle));
    }
    let shown_error = drafts.error.as_ref().or(data.as_ref().err());
    if let Some(message) = shown_error {
        fields.push(error_text(message));
    }
    let data = data.unwrap_or_default();

    fields.push(heading(&s.t(K::SectionSavedAccounts)));
    if data.accounts.is_empty() {
        fields.push(ui::note(&s.t(K::TokenAccountEmpty)));
    }
    let active_index = data.clamped_active_index();
    let count = data.accounts.len();
    for (index, account) in data.accounts.iter().enumerate() {
        fields.push(account_row(
            s,
            id,
            Position {
                index,
                count,
                active: index == active_index,
            },
            account,
            drafts,
            k,
        ));
    }

    fields.push(heading(&s.t(K::SectionAddAccount)));
    let both_filled =
        !drafts.add_label.text.trim().is_empty() && !drafts.add_token.text.trim().is_empty();
    let add_form = col()
        .gap(8.0)
        .child(
            TextInput::new(&drafts.add_label)
                .placeholder(&s.t(K::TokenAccountLabelPlaceholder))
                .on_edit(add_label_text)
                .on_submit(submit_add)
                .build(k)
                .key("token-add-label"),
        )
        .child(
            TextInput::new(&drafts.add_token)
                .placeholder(&s.t(K::TokenAccountTokenPlaceholder))
                .on_edit(add_token_text)
                .on_submit(submit_add)
                .build(k)
                .key("token-add-token"),
        )
        .child(row().child(tok_button(
            "token-add".to_owned(),
            &s.t(K::TokenAccountAddButton),
            true,
            both_filled,
            TokAct::Add,
        )));
    fields.push(add_form);

    ui::group(
        "provider-token-accounts-group",
        Some(&s.t(K::SectionTokenAccounts)),
        fields,
        None,
    )
}

struct Position {
    index: usize,
    count: usize,
    active: bool,
}

fn account_row(
    s: &SettingsWin,
    id: ProviderId,
    position: Position,
    account: &TokenAccount,
    drafts: &TokenDrafts,
    k: &Kit,
) -> El {
    let p = ui::pal();
    let Position {
        index,
        count,
        active,
    } = position;
    let editing = drafts.edit_index == Some(index);
    let mut head = row().gap(8.0).center_y().child(
        text(account.label.as_str())
            .font(TextStyle::new(13.0, 600.0))
            .color(p.text),
    );
    if active {
        head = head.child(
            text(s.t(K::TokenAccountActive))
                .font(TextStyle::new(11.0, 600.0))
                .color(p.accent),
        );
    }
    let mut meta = format!(
        "{}: {}",
        s.t(K::TokenAccountAddedPrefix),
        account
            .added_at_datetime()
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
    );
    if let Some(used) = account.last_used_datetime() {
        meta.push_str(&format!(
            " · {}: {}",
            s.t(K::TokenAccountUsedPrefix),
            used.with_timezone(&Local).format("%Y-%m-%d %H:%M")
        ));
    }
    let mut card = col()
        .key(format!("token-account-{index}"))
        .gap(6.0)
        .child(head)
        .child(text(meta).font(TextStyle::new(11.0, 400.0)).color(p.text_2));
    if id == ProviderId::Claude {
        if let Some(dir) = account.claude_config_directory.as_deref() {
            let mut line = row().gap(8.0).center_y().child(
                text(format!(
                    "{}: {dir}",
                    s.t(K::TokenAccountClaudeConfigDirLabel)
                ))
                .font(TextStyle::new(11.0, 400.0))
                .color(p.text_2),
            );
            if !is_config_directory_available(dir) {
                line = line.child(
                    text(s.t(K::TokenAccountClaudeConfigDirUnavailable))
                        .font(TextStyle::new(11.0, 400.0))
                        .color(p.error),
                );
            }
            line = line.child(tok_button(
                format!("token-clear-dir-{index}"),
                &s.t(K::TokenAccountClaudeConfigDirClear),
                false,
                true,
                TokAct::ClearDir(index),
            ));
            card = card.child(line);
        }
    }
    if editing {
        card = card.child(edit_form(s, drafts, k));
    } else {
        let mut actions = row().gap(8.0).child(tok_button(
            format!("token-edit-{index}"),
            &s.t(K::TokenAccountEdit),
            false,
            true,
            TokAct::Edit(index),
        ));
        if index > 0 {
            actions = actions.child(tok_button(
                format!("token-up-{index}"),
                &s.t(K::TokenAccountMoveUp),
                false,
                true,
                TokAct::MoveUp(index),
            ));
        }
        if index + 1 < count {
            actions = actions.child(tok_button(
                format!("token-down-{index}"),
                &s.t(K::TokenAccountMoveDown),
                false,
                true,
                TokAct::MoveDown(index),
            ));
        }
        if !active {
            actions = actions.child(tok_button(
                format!("token-active-{index}"),
                &s.t(K::TokenAccountSetActive),
                false,
                true,
                TokAct::SetActive(index),
            ));
        }
        actions = actions.child(tok_button(
            format!("token-remove-{index}"),
            &s.t(K::TokenAccountRemove),
            false,
            true,
            TokAct::Remove(index),
        ));
        card = card.child(actions);
    }
    card
}

fn edit_form(s: &SettingsWin, drafts: &TokenDrafts, k: &Kit) -> El {
    let label_filled = !drafts.edit_label.text.trim().is_empty();
    col()
        .gap(8.0)
        .px(12.0)
        .py(6.0)
        .child(
            TextInput::new(&drafts.edit_label)
                .placeholder(&s.t(K::TokenAccountLabelPlaceholder))
                .on_edit(edit_label_text)
                .on_submit(submit_save)
                .build(k)
                .key("token-edit-label"),
        )
        .child(
            TextInput::new(&drafts.edit_token)
                .placeholder(&s.t(K::TokenAccountTokenPlaceholder))
                .on_edit(edit_token_text)
                .on_submit(submit_save)
                .build(k)
                .key("token-edit-token"),
        )
        .child(
            text(s.t(K::TokenAccountEditKeepCredentialHint))
                .font(TextStyle::new(11.0, 400.0))
                .color(ui::pal().text_2),
        )
        .child(
            row()
                .gap(8.0)
                .child(tok_button(
                    "token-edit-cancel".to_owned(),
                    &s.t(K::TokenAccountEditCancel),
                    false,
                    true,
                    TokAct::CancelEdit,
                ))
                .child(tok_button(
                    "token-edit-save".to_owned(),
                    &s.t(K::TokenAccountEditSave),
                    true,
                    label_filled,
                    TokAct::Save,
                )),
        )
}

fn heading(label: &str) -> El {
    text(label)
        .font(TextStyle::new(12.0, 600.0))
        .color(ui::pal().text_2)
}

fn error_text(message: &str) -> El {
    text(message)
        .font(TextStyle::new(12.0, 400.0))
        .color(ui::pal().error)
}

/// A button that runs `token_run` when `enabled`; a disabled one is dimmed and takes no press.
fn tok_button(key: String, label: &str, primary: bool, enabled: bool, act: TokAct) -> El {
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
    if enabled {
        button.on_press(move |s: &mut SettingsWin| token_run(s, act.clone()))
    } else {
        button.opacity(0.45)
    }
}
