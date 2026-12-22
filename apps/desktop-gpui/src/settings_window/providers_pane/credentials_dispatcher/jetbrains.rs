//! Tauri: credentials/JetBrainsCreds.tsx.
//! Ported: the status row, the detected IDE list (name, path, status, Open folder), the helper line,
//! the custom path box (Enter or Save runs the Tauri checks: trimmed, non-empty, absolute, existing
//! directory; a failed check or save shows in the inline error line), and Refresh detection.
//! Deviations: Open folder reveals the IDE entry in its folder (GPUI has no openPath); Refresh
//! re-scans the IDE list only and does not refresh providers; no blur-save (Tauri has none).
use super::*;
use crate::KeyboardFocus;
use codexbar::locale::{LocaleKey as K, format_locale, get_text};

fn jetbrains_ide_name(path: &std::path::Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn jetbrains_fail(this: &mut SettingsView, cx: &mut Context<SettingsView>, key: &str, msg: String) {
    this.prov_error_set(key, Some(msg));
    cx.notify();
}

impl SettingsView {
    pub(crate) fn cred_jetbrains(&self, cx: &mut Context<Self>) -> Div {
        let lang = self.lang();
        let title: SharedString = get_text(lang, K::CredentialsSectionTitle).into();
        let label: SharedString = get_text(lang, K::CredsJetBrainsCustomPathLabel).into();
        let placeholder: SharedString =
            get_text(lang, K::CredsJetBrainsCustomPathPlaceholder).into();
        let save_label: SharedString = get_text(lang, K::CredsSavePathAction).into();
        let refresh_label: SharedString = get_text(lang, K::CredsRefreshDetectionAction).into();
        let open_label: SharedString = get_text(lang, K::CredsOpenFolderAction).into();
        let saved = self.settings.jetbrains_ide_base_path().trim().to_string();
        let key = format!("jetbrains-path:{}", ProviderId::JetBrains.cli_name());

        // Detected IDEs, plus the saved override (shown as not detected) when it is not in the scan.
        let mut entries: Vec<(String, String, bool)> =
            codexbar::host::session::jetbrains_detected_ide_paths()
                .iter()
                .map(|p| {
                    (
                        jetbrains_ide_name(p),
                        p.to_string_lossy().into_owned(),
                        true,
                    )
                })
                .collect();
        if !saved.is_empty() && !entries.iter().any(|(_, p, _)| p == &saved) {
            entries.push((
                jetbrains_ide_name(std::path::Path::new(&saved)),
                saved.clone(),
                false,
            ));
        }

        let kb = key.clone();
        let save = std::rc::Rc::new(
            move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                let text = this.prov_field_text(&kb, cx);
                let trimmed = text.trim().to_string();
                if trimmed.is_empty() {
                    let msg = get_text(this.lang(), K::JetBrainsPathEmpty);
                    return jetbrains_fail(this, cx, &kb, msg);
                }
                let pb = std::path::PathBuf::from(&trimmed);
                if !pb.is_absolute() {
                    let msg = get_text(this.lang(), K::JetBrainsPathNotAbsolute);
                    return jetbrains_fail(this, cx, &kb, msg);
                }
                if !pb.is_dir() {
                    let msg = format_locale(this.lang(), K::JetBrainsPathNotDirectory, &[&trimmed]);
                    return jetbrains_fail(this, cx, &kb, msg);
                }
                this.update(cx, |s| {
                    s.set_jetbrains_ide_base_path(pb.to_string_lossy().into_owned())
                });
                this.prov_error_set(&kb, None);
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
        // The live box text drives the status and helper lines, as in Tauri (customPath state).
        let custom_now = input.read(cx).text().trim().to_string();
        let has_text = !custom_now.is_empty();
        let any_detected = entries.iter().any(|e| e.2);

        let status_key = if any_detected || has_text {
            K::CredsStatusDetected
        } else {
            K::CredsStatusNotDetected
        };
        let status: SharedString = get_text(lang, status_key).into();
        let helper: String = match entries.iter().find(|e| e.2) {
            Some((_, path, _)) => format!(
                "{} {}.",
                get_text(lang, K::CredsJetBrainsHelperDetectedPrefix),
                path
            ),
            None if has_text => format!(
                "{} {}.",
                get_text(lang, K::CredsJetBrainsHelperCustomPrefix),
                custom_now
            ),
            None => get_text(lang, K::CredsJetBrainsHelperMissing).to_string(),
        };

        let mut rows: Vec<AnyElement> = vec![SettingsView::field(
            get_text(lang, K::CredsJetBrainsLabel).into(),
            None,
            cred_value(status),
        )];

        if !entries.is_empty() {
            let list = entries
                .iter()
                .enumerate()
                .map(|(i, (name, path, detected))| {
                    let status_key = if *detected {
                        K::CredsStatusDetected
                    } else {
                        K::CredsStatusNotDetected
                    };
                    let p = std::path::PathBuf::from(path);
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .py(px(4.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_color(rgb(crate::theme::current().text))
                                        .child(SharedString::from(name.clone())),
                                )
                                .child(
                                    div()
                                        .text_color(rgb(crate::theme::current().text_2))
                                        .child(SharedString::from(path.clone())),
                                ),
                        )
                        .child(cred_caption(get_text(lang, status_key)))
                        .child(
                            div()
                                .id(SharedString::from(format!("jetbrains-open:{i}")))
                                .focus_ring(crate::theme::current().accent)
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(6.0))
                                .border_1()
                                .border_color(white(0.12))
                                .text_color(rgb(crate::theme::current().text))
                                .role(Role::Button)
                                .aria_label(open_label.clone())
                                .child(open_label.clone())
                                .on_press(move |_, _, cx| cx.reveal_path(&p)),
                        )
                });
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .children(list)
                    .into_any_element(),
            );
        }

        rows.push(cred_caption(helper));

        let input_row = div().flex().flex_col().gap(px(6.0)).child(input);
        let s2 = save.clone();
        let actions = div()
            .flex()
            .gap(px(8.0))
            .child(
                SettingsView::button("jetbrains-path-save", save_label, has_text)
                    .on_press(cx.listener(move |this, _, _, cx| s2(this, cx))),
            )
            .child(
                SettingsView::button("jetbrains-refresh", refresh_label, true)
                    .on_press(cx.listener(|_this, _, _, cx| cx.notify())),
            );
        let mut editor = input_row.child(actions);
        if let Some(error) = self.prov_error(&key) {
            editor = editor.child(error);
        }
        rows.push(SettingsView::field(label, None, editor.into_any_element()));

        cred_section(title, rows)
    }
}
