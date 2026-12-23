//! Tauri: credentials/KiroCreds.tsx. Status is "Available" when kiro-cli resolves on PATH or in the
//! known install locations. The path is shown with an Open folder button; when missing, the
//! not-found help shows.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    pub(crate) fn cred_kiro(&self) -> Div {
        let lang = self.lang();
        let title: SharedString = get_text(lang, K::CredentialsSectionTitle).into();
        let label: SharedString = get_text(lang, K::CredsKiroLabel).into();
        let found = codexbar::providers::kiro::find_kiro_cli();
        let status = if found.is_some() {
            K::CredsStatusAvailable
        } else {
            K::CredsStatusUnavailable
        };
        let mut control = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(cred_value(get_text(lang, status)));
        match found {
            Some(path) => {
                control = control.child(cred_caption(format!(
                    "{} {}",
                    get_text(lang, K::CredsKiroHelperAvailablePrefix),
                    path.display()
                )));
                control = control.child(
                    div().flex().gap(px(8.0)).child(
                        SettingsView::button(
                            "kiro-open-folder",
                            get_text(lang, K::CredsOpenFolderAction).into(),
                            false,
                        )
                        .on_press(move |_, _, cx| cx.reveal_path(&path)),
                    ),
                );
            }
            None => {
                control = control.child(cred_caption(get_text(lang, K::CredsKiroHelperMissing)));
            }
        }
        cred_section(
            title,
            vec![SettingsView::field(label, None, control.into_any_element())],
        )
    }
}
