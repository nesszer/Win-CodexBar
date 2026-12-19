//! Providers pane OpenRouter management key: whether one is saved, a masked field to set it and a button to clear it. Owned by piece C3. Ported from the GPUI providers pane (credentials_dispatcher/openrouter.rs); Tauri: credentials/OpenRouterManagementCreds.tsx.

use super::*;

const MAX_SECRET_LEN: usize = 4096;

pub(super) fn section(s: &SettingsWin, k: &Kit) -> El {
    let id = ProviderId::OpenRouter;
    let saved = s.settings.management_api_token(id).is_some();
    let blank = TextEdit::new("").secure();
    let draft = credentials(s).openrouter_token.get(id).unwrap_or(&blank);
    let placeholder = if saved {
        s.t(K::OpenRouterManagementKeyConfigured)
    } else {
        String::new()
    };
    let input = TextInput::new(draft)
        .placeholder(&placeholder)
        .on_edit(openrouter_text)
        .on_submit(save_openrouter_token)
        .build(k)
        .key("openrouter-mgmt-input");
    let valid = valid_secret(&draft.text);
    let status = if saved {
        s.t(K::KeySet)
    } else {
        s.t(K::ApiKeyNotSet)
    };
    let mut actions = row().gap(8.0).child(
        ui::button(
            "openrouter-mgmt-save",
            &s.t(K::Save),
            true,
            save_openrouter_token,
        )
        .disabled(!valid),
    );
    if saved {
        actions = actions.child(ui::button(
            "openrouter-mgmt-clear",
            &s.t(K::Remove),
            false,
            clear_openrouter_token,
        ));
    }
    let control = col()
        .w(320.0)
        .gap(8.0)
        .child(status_text(&status))
        .child(input)
        .child(actions);
    let field = ui::field(
        "provider-openrouter-field",
        &s.t(K::OpenRouterManagementKeyLabel),
        None,
        control,
    );
    ui::group(
        "provider-openrouter-group",
        Some(&s.t(K::OpenRouterManagementKeyTitle)),
        vec![field],
        None,
    )
}

fn valid_secret(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty() && value.len() <= MAX_SECRET_LEN && !value.contains(['\r', '\n'])
}

fn openrouter_text(s: &mut SettingsWin) -> &mut TextEdit {
    credentials_mut(s)
        .openrouter_token
        .get_mut_with(ProviderId::OpenRouter, || TextEdit::new("").secure())
}

fn save_openrouter_token(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = ProviderId::OpenRouter;
    let value = credentials(s)
        .openrouter_token
        .get(id)
        .map(|draft| draft.text.trim().to_owned())
        .unwrap_or_default();
    if !valid_secret(&value) {
        return;
    }
    s.update(|settings| settings.set_management_api_token(id, Some(value)));
    credentials_mut(s).openrouter_token.set(id, None);
}

fn clear_openrouter_token(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = ProviderId::OpenRouter;
    s.update(|settings| settings.set_management_api_token(id, None));
    credentials_mut(s).openrouter_token.set(id, None);
}
