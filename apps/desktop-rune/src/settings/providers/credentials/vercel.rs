//! Providers pane Vercel access token: whether one is saved, a masked field to set it, a button to remove it and a help line. Owned by piece C3. Ported from the GPUI providers pane (credentials_dispatcher/vercel.rs); Tauri: credentials/VercelAccessTokenCreds.tsx.

use super::*;

const MAX_TOKEN_LEN: usize = 16 * 1024;

pub(super) fn section(s: &SettingsWin, k: &Kit) -> El {
    let id = ProviderId::Vercel;
    let saved = s.settings.management_api_token(id).is_some();
    let blank = TextEdit::new("").secure();
    let draft = credentials(s).vercel_token.get(id).unwrap_or(&blank);
    let placeholder = if saved {
        s.t(K::VercelAccessTokenConfigured)
    } else {
        String::new()
    };
    let input = TextInput::new(draft)
        .placeholder(&placeholder)
        .on_edit(vercel_text)
        .on_submit(save_vercel_token)
        .build(k)
        .key("vercel-token-input");
    let status = if saved {
        s.t(K::KeySet)
    } else {
        s.t(K::ApiKeyNotSet)
    };
    let mut actions = row().gap(8.0).child(ui::button(
        "vercel-token-save",
        &s.t(K::Save),
        true,
        save_vercel_token,
    ));
    if saved {
        actions = actions.child(ui::button(
            "vercel-token-remove",
            &s.t(K::Remove),
            false,
            remove_vercel_token,
        ));
    }
    let control = col()
        .w(320.0)
        .gap(8.0)
        .child(status_text(&status))
        .child(input)
        .child(actions);
    let field = ui::field(
        "provider-vercel-field",
        &s.t(K::VercelAccessTokenLabel),
        None,
        control,
    );
    ui::group(
        "provider-vercel-group",
        Some(&s.t(K::VercelAccessTokenTitle)),
        vec![field, status_text(&s.t(K::VercelAccessTokenHelp))],
        None,
    )
}

fn valid_token(value: &str) -> bool {
    let value = value.trim();
    !value.is_empty() && value.len() <= MAX_TOKEN_LEN && !value.contains(['\r', '\n'])
}

fn vercel_text(s: &mut SettingsWin) -> &mut TextEdit {
    credentials_mut(s)
        .vercel_token
        .get_mut_with(ProviderId::Vercel, || TextEdit::new("").secure())
}

fn save_vercel_token(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = ProviderId::Vercel;
    let value = credentials(s)
        .vercel_token
        .get(id)
        .map(|draft| draft.text.trim().to_owned())
        .unwrap_or_default();
    if !valid_token(&value) {
        return;
    }
    s.update(|settings| settings.set_management_api_token(id, Some(value)));
    credentials_mut(s).vercel_token.set(id, None);
}

fn remove_vercel_token(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = ProviderId::Vercel;
    s.update(|settings| settings.set_management_api_token(id, None));
    credentials_mut(s).vercel_token.set(id, None);
}
