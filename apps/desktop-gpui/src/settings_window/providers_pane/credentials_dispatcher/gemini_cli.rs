//! Tauri: credentials/GeminiCliCreds.tsx. Status is "Authenticated" when the OAuth file exists
//! (~/.gemini/oauth_creds.json). The file path is shown with an Open folder button; when signed
//! out, the setup help and the setup button (the provider dashboard URL, when one is known) show.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};
use std::path::PathBuf;

/// Copy and element ids for a sign-in file row (Gemini CLI, Vertex AI).
pub(crate) struct SignInFileCopy {
    pub(crate) prefix: K,
    pub(crate) setup_help: K,
    pub(crate) setup_action: K,
    pub(crate) open_id: &'static str,
    pub(crate) setup_id: &'static str,
}

impl SettingsView {
    /// Setup link for a provider: the region dashboard, else the login-method dashboard.
    pub(crate) fn cred_setup_url(&self, id: ProviderId) -> Option<String> {
        let provider = codexbar::providers::instantiate_provider(id);
        provider
            .dashboard_url_for_region(self.settings.api_region(id))
            .or_else(|| {
                provider
                    .dashboard_url_for_login_method(None)
                    .map(str::to_string)
            })
    }

    /// Status, helper line and buttons for a sign-in file. `path` is the file when it exists.
    pub(crate) fn cred_sign_in_file(
        &self,
        id: ProviderId,
        path: Option<PathBuf>,
        copy: SignInFileCopy,
    ) -> Div {
        let lang = self.lang();
        let status = if path.is_some() {
            K::CredsStatusAuthenticated
        } else {
            K::CredsStatusNotSignedIn
        };
        let mut control = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(cred_value(get_text(lang, status)));
        let mut buttons: Vec<AnyElement> = Vec::new();
        match path {
            Some(path) => {
                control = control.child(cred_caption(format!(
                    "{} {}",
                    get_text(lang, copy.prefix),
                    path.display()
                )));
                buttons.push(
                    SettingsView::button(
                        copy.open_id,
                        get_text(lang, K::CredsOpenFolderAction).into(),
                        false,
                    )
                    .on_press(move |_, _, cx| cx.reveal_path(&path))
                    .into_any_element(),
                );
            }
            None => {
                control = control.child(cred_caption(get_text(lang, copy.setup_help)));
                if let Some(url) = self.cred_setup_url(id) {
                    buttons.push(
                        SettingsView::button(
                            copy.setup_id,
                            get_text(lang, copy.setup_action).into(),
                            true,
                        )
                        .on_press(move |_, _, cx| cx.open_url(&url))
                        .into_any_element(),
                    );
                }
            }
        }
        if !buttons.is_empty() {
            control = control.child(div().flex().gap(px(8.0)).children(buttons));
        }
        control
    }

    pub(crate) fn cred_gemini_cli(&self) -> Div {
        let lang = self.lang();
        let title: SharedString = get_text(lang, K::CredentialsSectionTitle).into();
        let label: SharedString = get_text(lang, K::CredsGeminiCliLabel).into();
        let control = self.cred_sign_in_file(
            ProviderId::Gemini,
            codexbar::host::session::gemini_cli_credentials_path(),
            SignInFileCopy {
                prefix: K::CredsGeminiCliHelperPrefix,
                setup_help: K::CredsGeminiCliSetupHelp,
                setup_action: K::CredsGeminiCliSetupAction,
                open_id: "gemini-cli-open-folder",
                setup_id: "gemini-cli-setup",
            },
        );
        cred_section(
            title,
            vec![SettingsView::field(label, None, control.into_any_element())],
        )
    }
}
