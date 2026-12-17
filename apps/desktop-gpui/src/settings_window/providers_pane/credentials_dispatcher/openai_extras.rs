//! Tauri: credentials/OpenAiExtras.tsx. Shows the saved workspace id per provider. Editing
//! (text input plus save) is not wired yet. Labels other than OpenAI's title are English literals
//! (TODO locale) until their keys are added to locale_keys!.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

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

/// (section title, row label) for each provider. TODO locale for every literal here.
fn extra_copy(id: ProviderId) -> (&'static str, &'static str) {
    match id {
        ProviderId::LiteLLM => ("LiteLLM API", "Base URL"),
        ProviderId::LLMMan => ("LLMMan API", "Base URL"),
        ProviderId::Devin => ("Devin API", "Organization"),
        ProviderId::OpenCodeGo => ("OpenCode Go workspace", "Workspace ID"),
        ProviderId::Zed => ("Zed API", "API URL"),
        ProviderId::Sub2Api => ("Sub2API", "Base URL"),
        ProviderId::LLMProxy => ("LLM Proxy", "Base URL"),
        ProviderId::Xai => ("xAI team", "Team ID"),
        ProviderId::Fireworks => ("Fireworks account", "Account slug"),
        ProviderId::GitKraken => ("GitKraken organization", "Organization ID"),
        ProviderId::Exa => ("Exa API", "API key ID"),
        ProviderId::Cosmic => ("Cosmic project", "Project ID"),
        ProviderId::Flora => ("Flora workspace", "Workspace ID"),
        ProviderId::Vercel => ("Vercel team", "Team ID"),
        _ => ("OpenAI Admin API", "Project ID"),
    }
}

impl SettingsView {
    pub(crate) fn cred_openai_extras(&self, id: ProviderId) -> Div {
        let (literal_title, literal_label) = extra_copy(id);
        let title: SharedString = if matches!(id, ProviderId::OpenAIApi) {
            get_text(self.lang(), K::OpenAiAdminApiTitle).into()
        } else {
            literal_title.into()
        };
        let current = self.settings.workspace_id(id).trim().to_string();
        let shown = if current.is_empty() {
            "—".to_string()
        } else {
            current
        };
        cred_section(
            title,
            vec![
                SettingsView::field(literal_label.into(), None, cred_value(shown)),
                SettingsView::field("Value".into(), None, cred_not_ported()),
            ],
        )
    }
}
