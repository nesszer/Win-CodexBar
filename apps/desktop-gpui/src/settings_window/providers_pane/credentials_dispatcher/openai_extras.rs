//! Tauri: credentials/OpenAiExtras.tsx. Per provider: the workspace id box (shared TextInput)
//! with its saved value, validation (validate_provider_workspace_value) and a Save button.
//! Enter in the box and the Save button both save. Save is enabled only when the draft differs
//! from the saved value. The LiteLLM base URL cannot change while a LiteLLM API key is saved (the
//! Tauri retarget rule). Save errors show inline. Not ported: the busy state. Blur-save is not
//! supported (Tauri has none). Labels with no locale key are English literals (TODO locale).
use super::*;
use codexbar::locale::LocaleKey as K;
use codexbar::settings::{ApiKeys, validate_provider_workspace_value};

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

/// A locale key when one exists, else an English literal.
#[derive(Clone, Copy)]
enum ExtraText {
    Key(K),
    Lit(&'static str), // TODO locale
}

/// Copy for one provider's workspace row (title, field label, help, placeholder).
struct ExtraCopy {
    title: ExtraText,
    label: ExtraText,
    help: ExtraText,
    placeholder: ExtraText,
}

fn extra_copy(id: ProviderId) -> ExtraCopy {
    use ExtraText::{Key, Lit};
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
            Lit("wrk_..."),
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
            Lit("xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx"),
        ),
        ProviderId::Fireworks => copy(
            Key(K::FireworksAccountTitle),
            Key(K::FireworksAccountSlugLabel),
            Key(K::FireworksAccountHelp),
            Lit("your-account-slug"),
        ),
        ProviderId::GitKraken => copy(
            Key(K::GitKrakenOrgTitle),
            Key(K::GitKrakenOrgIdLabel),
            Key(K::GitKrakenOrgHelp),
            Lit("organization-id"),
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
            Lit("ws_…"),
        ),
        ProviderId::Vercel => copy(
            Key(K::VercelTeamTitle),
            Key(K::VercelTeamIdLabel),
            Key(K::VercelTeamIdHelp),
            Lit("team_..."),
        ),
        _ => copy(
            Key(K::OpenAiAdminApiTitle),
            Key(K::OpenAiProjectIdLabel),
            Key(K::OpenAiProjectIdHelp),
            Key(K::OpenAiProjectIdPlaceholder),
        ),
    }
}

impl SettingsView {
    fn extra_text(&self, text: ExtraText) -> SharedString {
        match text {
            ExtraText::Key(key) => self.t(key),
            ExtraText::Lit(lit) => lit.into(),
        }
    }

    pub(crate) fn cred_openai_extras(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let cli = id.cli_name();
        let copy = extra_copy(id);
        let key = format!("workspace:{cli}");
        let saved = self.settings.workspace_id(id).trim().to_string();

        // Shared by Enter (on_submit) and the Save button. Validates like Tauri, refuses a LiteLLM
        // base URL change while a LiteLLM key is saved, then writes through SettingsView::update.
        let save = {
            let key = key.clone();
            move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                let raw = this.prov_field_text(&key, cx);
                let next = match validate_provider_workspace_value(id, &raw) {
                    Ok(next) => next,
                    Err(e) => {
                        this.prov_error_set(&key, Some(e.to_string()));
                        cx.notify();
                        return;
                    }
                };
                this.prov_error_set(&key, None);
                cx.notify();
                if next == this.settings.workspace_id(id).trim() {
                    return;
                }
                if id == ProviderId::LiteLLM && !next.is_empty() {
                    let current = this.settings.workspace_id(id).trim().trim_end_matches('/');
                    let proposed = next.trim_end_matches('/');
                    if !current.eq_ignore_ascii_case(proposed) && ApiKeys::load().has_key(cli) {
                        // TODO locale
                        this.prov_error_set(
                            &key,
                            Some("The LiteLLM base URL can't change while an API key is saved. Remove the key first.".to_string()),
                        );
                        cx.notify();
                        return;
                    }
                }
                this.update(cx, move |s| s.set_workspace_id(id, next));
            }
        };
        let save = std::rc::Rc::new(save);

        let s1 = save.clone();
        let initial = saved.clone();
        let input = self.prov_field(
            &key,
            self.extra_text(copy.placeholder),
            false,
            move || initial,
            move |this, _, cx| s1(this, cx),
            cx,
        );
        let changed = input.read(cx).text().trim() != saved;
        let s2 = save.clone();
        let mut control = div().flex().flex_col().gap(px(6.0)).child(input).child(
            div().flex().gap(px(8.0)).child(
                Self::button("workspace-save", self.t(K::Save), changed)
                    .on_click(cx.listener(move |this, _, _, cx| s2(this, cx))),
            ),
        );
        if let Some(err) = self.prov_error(&key) {
            control = control.child(err);
        }
        let control = control.into_any_element();

        cred_section(
            self.extra_text(copy.title),
            vec![SettingsView::field(
                self.extra_text(copy.label),
                Some(self.extra_text(copy.help)),
                control,
            )],
        )
    }
}
