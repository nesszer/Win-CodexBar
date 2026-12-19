//! Tauri: credentials/VertexAiCreds.tsx. Status is "Authenticated" when Google Cloud credentials
//! resolve (GOOGLE_APPLICATION_CREDENTIALS or the gcloud application-default file). Shares the
//! sign-in file row with Gemini CLI.
use super::gemini_cli::SignInFileCopy;
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    pub(crate) fn cred_vertex_ai(&self) -> Div {
        let lang = self.lang();
        let title: SharedString = get_text(lang, K::CredentialsSectionTitle).into();
        let label: SharedString = get_text(lang, K::CredsVertexAiLabel).into();
        let control = self.cred_sign_in_file(
            ProviderId::VertexAI,
            codexbar::host::session::vertexai_credentials_path(),
            SignInFileCopy {
                prefix: K::CredsVertexAiHelperPrefix,
                setup_help: K::CredsVertexAiSetupHelp,
                setup_action: K::CredsVertexAiSetupAction,
                open_id: "vertex-ai-open-folder",
                setup_id: "vertex-ai-setup",
            },
        );
        cred_section(
            title,
            vec![SettingsView::field(label, None, control.into_any_element())],
        )
    }
}
