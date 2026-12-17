//! Tauri: credentials/JetBrainsCreds.tsx. The custom IDE path box is editable (shared TextInput).
//! Enter or the Save button runs the Tauri command's checks (trimmed, non-empty, absolute, an
//! existing directory) and saves through Settings; a failed check or save goes to stderr.
//! Not ported: saving on blur, the inline error line, the detected IDE list with its Open folder
//! buttons, and Refresh detection (those stay captioned).
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    pub(crate) fn cred_jetbrains(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.lang();
        let title: SharedString = get_text(lang, K::CredentialsSectionTitle).into();
        let label: SharedString = get_text(lang, K::CredsJetBrainsCustomPathLabel).into();
        let placeholder: SharedString =
            get_text(lang, K::CredsJetBrainsCustomPathPlaceholder).into();
        let save_label: SharedString = get_text(lang, K::CredsSavePathAction).into();
        let saved = self.settings.jetbrains_ide_base_path().trim().to_string();
        let key = format!("jetbrains-path:{}", ProviderId::JetBrains.cli_name());

        let kb = key.clone();
        let save = std::rc::Rc::new(
            move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                let text = this.prov_field_text(&kb, cx);
                let trimmed = text.trim().to_string();
                if trimmed.is_empty() {
                    eprintln!("settings: JetBrains IDE path is empty");
                    return;
                }
                let pb = std::path::PathBuf::from(&trimmed);
                if !pb.is_absolute() {
                    eprintln!("settings: JetBrains IDE path must be absolute");
                    return;
                }
                if !pb.is_dir() {
                    eprintln!("settings: JetBrains IDE path is not a directory: {trimmed}");
                    return;
                }
                let mut settings = codexbar::settings::Settings::load();
                settings.set_jetbrains_ide_base_path(pb.to_string_lossy().into_owned());
                if let Err(e) = settings.save() {
                    eprintln!("settings: JetBrains IDE path save: {e}");
                    return;
                }
                cx.notify();
            },
        );

        let s1 = save.clone();
        let input = self.prov_field(
            &key,
            placeholder,
            false,
            move || saved,
            move |this, _text: String, cx| s1(this, cx),
            cx,
        );
        let has_text = !input.read(cx).text().trim().is_empty();
        let s2 = save.clone();
        let editor = div().flex().flex_col().gap(px(6.0)).child(input).child(
            div().flex().gap(px(8.0)).child(
                SettingsView::button("jetbrains-path-save", save_label, has_text)
                    .on_click(cx.listener(move |this, _, _, cx| s2(this, cx))),
            ),
        );

        cred_section(
            title,
            vec![
                SettingsView::field(label, None, editor.into_any_element()),
                SettingsView::field("Detected IDEs".into(), None, cred_not_ported()),
            ],
        )
    }
}
