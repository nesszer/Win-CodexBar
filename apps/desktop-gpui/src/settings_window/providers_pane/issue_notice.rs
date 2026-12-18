//! Tauri: surfaces/settings/providers/ProviderIssueNotice.tsx.
//! Ported: the title line, a copy button, and the error text with emails hidden
//! under hide_personal_info. Not ported: the state-label preview (Rust has no
//! provider state label), the privacy-safe detail line, the Show/Hide details
//! toggle (its expanded flag needs a providers_pane.rs slot), and the 900 ms
//! "copied" label (needs a per-view flag). The notice always shows the full error.
use super::*;
use codexbar::core::PersonalInfoRedactor;
use gpui::ClipboardItem;

impl SettingsView {
    pub(crate) fn prov_issue_notice(
        &self,
        id: ProviderId,
        error: String,
        _cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::current();
        let name = id.display_name();
        let title = format_locale(self.lang(), K::ProviderLastFetchFailedTitle, &[name]);
        // Copy the same masked text that is shown, so hidden emails stay hidden.
        let shown = PersonalInfoRedactor::hide_emails_in_text(
            Some(&error),
            self.settings.hide_personal_info,
        )
        .unwrap_or_default();
        let copy_text = format!("{name}: {shown}");
        let copy = Self::button("prov-issue-copy", self.t(K::ActionCopyError), false).on_click(
            move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
            },
        );
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(12.0))
                    .text_color(rgb(t.text))
                    .child(SharedString::from(title)),
            )
            .child(copy);
        let body = div()
            .text_size(px(12.0))
            .text_color(rgb(t.error_row))
            .child(SharedString::from(shown.replace(['\r', '\n'], " ")));
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(white(0.1))
            .bg(white(0.04))
            .child(header)
            .child(body)
    }
}
