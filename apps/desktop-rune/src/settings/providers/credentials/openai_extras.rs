//! Providers pane workspace extra: the workspace, project, team or base URL id some providers need, in one text box with a Save button. Enter in the box saves too, and Save is enabled only when the draft differs from the saved value. Owned by piece C3. Ported from the GPUI providers pane (credentials_dispatcher/openai_extras.rs); Tauri: credentials/OpenAiExtras.tsx. Not ported: the LiteLLM base URL lock (LiteLlmBaseUrlLocked is not in the locale), the busy state and blur-save.

use super::*;
use codexbar::settings::validate_provider_workspace_value;

/// Providers that get the workspace extra row (WORKSPACE_EXTRA_IDS in the Tauri source).
pub(super) fn has_workspace_extra(id: ProviderId) -> bool {
    matches!(
        id,
        ProviderId::OpenAIApi
            | ProviderId::LiteLLM
            | ProviderId::LLMMan
            | ProviderId::Devin
            | ProviderId::OpenCodeGo
            | ProviderId::Zed
            | ProviderId::Sub2Api
            | ProviderId::LLMProxy
            | ProviderId::Xai
            | ProviderId::Fireworks
            | ProviderId::GitKraken
            | ProviderId::Exa
            | ProviderId::Cosmic
            | ProviderId::Flora
            | ProviderId::Vercel
    )
}

/// A locale key, or a non-translatable example placeholder (e.g. `wrk_...`).
#[derive(Clone, Copy)]
enum ExtraText {
    Key(K),
    Example(&'static str),
}

/// Copy for one provider's workspace row (title, field label, help, placeholder).
struct ExtraCopy {
    title: ExtraText,
    label: ExtraText,
    help: ExtraText,
    placeholder: ExtraText,
}

fn extra_copy(id: ProviderId) -> ExtraCopy {
    use ExtraText::{Example, Key};
    let copy = |title, label, help, placeholder| ExtraCopy {
        title,
        label,
        help,
        placeholder,
    };
    match id {
        ProviderId::LiteLLM => copy(
            Key(K::LiteLlmApiTitle),
            Key(K::LiteLlmBaseUrlLabel),
            Key(K::LiteLlmBaseUrlHelp),
            Key(K::LiteLlmBaseUrlPlaceholder),
        ),
        ProviderId::LLMMan => copy(
            Key(K::LLMManApiTitle),
            Key(K::LLMManBaseUrlLabel),
            Key(K::LLMManBaseUrlHelp),
            Key(K::LLMManBaseUrlPlaceholder),
        ),
        ProviderId::Devin => copy(
            Key(K::DevinApiTitle),
            Key(K::DevinOrganizationLabel),
            Key(K::DevinOrganizationHelp),
            Key(K::DevinOrganizationPlaceholder),
        ),
        ProviderId::OpenCodeGo => copy(
            Key(K::OpenCodeGoWorkspaceTitle),
            Key(K::OpenCodeGoWorkspaceLabel),
            Key(K::OpenCodeGoWorkspaceHelp),
            Example("wrk_..."),
        ),
        ProviderId::Zed => copy(
            Key(K::ZedApiTitle),
            Key(K::ZedApiUrlLabel),
            Key(K::ZedApiUrlHelp),
            Key(K::ZedApiUrlPlaceholder),
        ),
        ProviderId::Sub2Api => copy(
            Key(K::Sub2ApiTitle),
            Key(K::Sub2ApiBaseUrlLabel),
            Key(K::Sub2ApiBaseUrlHelp),
            Key(K::Sub2ApiBaseUrlPlaceholder),
        ),
        ProviderId::LLMProxy => copy(
            Key(K::LlmProxyTitle),
            Key(K::LlmProxyBaseUrlLabel),
            Key(K::LlmProxyBaseUrlHelp),
            Key(K::LlmProxyBaseUrlPlaceholder),
        ),
        ProviderId::Xai => copy(
            Key(K::XaiTeamTitle),
            Key(K::XaiTeamIdLabel),
            Key(K::XaiTeamIdHelp),
            Example("xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"),
        ),
        ProviderId::Fireworks => copy(
            Key(K::FireworksAccountTitle),
            Key(K::FireworksAccountSlugLabel),
            Key(K::FireworksAccountHelp),
            Example("your-account-slug"),
        ),
        ProviderId::GitKraken => copy(
            Key(K::GitKrakenOrgTitle),
            Key(K::GitKrakenOrgIdLabel),
            Key(K::GitKrakenOrgHelp),
            Example("organization-id"),
        ),
        ProviderId::Exa => copy(
            Key(K::ExaApiTitle),
            Key(K::ExaApiKeyIdLabel),
            Key(K::ExaApiKeyIdHelp),
            Key(K::ExaApiKeyIdPlaceholder),
        ),
        ProviderId::Cosmic => copy(
            Key(K::CosmicProjectIdTitle),
            Key(K::CosmicProjectIdLabel),
            Key(K::CosmicProjectIdHelp),
            Key(K::CosmicProjectIdPlaceholder),
        ),
        ProviderId::Flora => copy(
            Key(K::FloraWorkspaceTitle),
            Key(K::FloraWorkspaceIdLabel),
            Key(K::FloraWorkspaceHelp),
            Example("ws_…"),
        ),
        ProviderId::Vercel => copy(
            Key(K::VercelTeamTitle),
            Key(K::VercelTeamIdLabel),
            Key(K::VercelTeamIdHelp),
            Example("team_..."),
        ),
        _ => copy(
            Key(K::OpenAiAdminApiTitle),
            Key(K::OpenAiProjectIdLabel),
            Key(K::OpenAiProjectIdHelp),
            Key(K::OpenAiProjectIdPlaceholder),
        ),
    }
}

fn extra_text(s: &SettingsWin, value: ExtraText) -> String {
    match value {
        ExtraText::Key(key) => s.t(key),
        ExtraText::Example(example) => example.to_owned(),
    }
}

pub(super) fn section(s: &SettingsWin, id: ProviderId, k: &Kit) -> El {
    let copy = extra_copy(id);
    let saved = s.settings.workspace_id(id).trim().to_owned();
    let blank = TextEdit::new(&saved);
    let draft = credentials(s).workspace.get(id).unwrap_or(&blank);
    let placeholder = extra_text(s, copy.placeholder);
    let input = TextInput::new(draft)
        .placeholder(&placeholder)
        .on_edit(workspace_text)
        .on_submit(save_workspace)
        .build(k)
        .key("workspace-input");
    let changed = draft.text.trim() != saved;
    let mut control = col()
        .w(320.0)
        .gap(8.0)
        .child(input)
        .child(row().gap(8.0).child(
            ui::button("workspace-save", &s.t(K::Save), true, save_workspace).disabled(!changed),
        ));
    if let Some(error) = credentials(s).workspace_error.get(id) {
        control = control.child(error_text(error));
    }
    ui::group(
        "provider-workspace-group",
        Some(&extra_text(s, copy.title)),
        vec![ui::field(
            "provider-workspace-field",
            &extra_text(s, copy.label),
            Some(&extra_text(s, copy.help)),
            control,
        )],
        None,
    )
}

fn workspace_text(s: &mut SettingsWin) -> &mut TextEdit {
    let id = active(s);
    let saved = s.settings.workspace_id(id).trim().to_owned();
    credentials_mut(s)
        .workspace
        .get_mut_with(id, || TextEdit::new(&saved))
}

fn save_workspace(s: &mut SettingsWin, _tx: &mut Tx) {
    let id = active(s);
    let raw = credentials(s)
        .workspace
        .get(id)
        .map(|draft| draft.text.clone())
        .unwrap_or_else(|| s.settings.workspace_id(id).to_owned());
    let next = match validate_provider_workspace_value(id, &raw) {
        Ok(next) => next,
        Err(message) => {
            credentials_mut(s).workspace_error.set(id, Some(message));
            return;
        }
    };
    credentials_mut(s).workspace_error.set(id, None);
    if next == s.settings.workspace_id(id).trim() {
        return;
    }
    s.update(|settings| settings.set_workspace_id(id, next));
}
