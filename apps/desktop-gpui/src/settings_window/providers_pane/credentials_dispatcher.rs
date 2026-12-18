//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/CredentialsDispatcher.tsx.
//! Routes a provider to its credential rows. One file per kind lives in
//! `credentials_dispatcher/`. Secrets are never displayed; only a set/not-set state.
//! Not dispatched: `copilot_seat` (Tauri never renders CopilotSeatCreditOptions), `claude_swap_path`
//! (already rendered by providers_pane/options.rs under the same key) and `claude_swap_accounts`
//! (belongs inside the Claude accounts section, not this dispatcher).
use super::*;

mod claude_swap_accounts;
mod claude_swap_path;
mod copilot_seat;
mod gemini_cli;
mod jetbrains;
mod kiro;
mod openai_extras;
mod openrouter;
mod vercel;
mod vertex_ai;

impl SettingsView {
    pub(crate) fn prov_credentials_dispatcher(
        &self,
        id: ProviderId,
        cx: &mut Context<Self>,
    ) -> Div {
        match id {
            ProviderId::Gemini => self.cred_gemini_cli(),
            ProviderId::VertexAI => self.cred_vertex_ai(),
            ProviderId::JetBrains => self.cred_jetbrains(cx),
            ProviderId::Kiro => self.cred_kiro(),
            ProviderId::OpenRouter => self.cred_openrouter(cx),
            ProviderId::Vercel => {
                stack(vec![self.cred_vercel(cx), self.cred_openai_extras(id, cx)])
            }
            _ if openai_extras::has_workspace_extra(id) => self.cred_openai_extras(id, cx),
            _ => div(),
        }
    }
}

/// A credentials section: title plus its rows, no footer.
pub(super) fn cred_section(title: SharedString, rows: Vec<AnyElement>) -> Div {
    SettingsView::group(Some(title), rows, None)
}

/// Read-only value text for a row.
pub(super) fn cred_value(value: impl Into<SharedString>) -> AnyElement {
    div()
        .text_color(rgb(crate::theme::current().text))
        .child(value.into())
        .into_any_element()
}

/// Muted caption text.
pub(super) fn cred_caption(value: impl Into<SharedString>) -> AnyElement {
    div()
        .text_color(rgb(crate::theme::current().text_2))
        .child(value.into())
        .into_any_element()
}
