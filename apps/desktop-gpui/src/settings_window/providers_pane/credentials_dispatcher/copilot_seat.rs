//! Tauri: credentials/CopilotSeatCreditOptions.tsx. Shows the saved seat-credit entitlement.
//! Ported: title, label, editable number box (Enter saves, empty clears, invalid is not saved),
//! helper text. Tauri also commits on blur; GPUI has no blur commit, so Enter is the only save.
//! Not ported: the inline invalid-value error line (the value is rejected and logged without it).
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    #[allow(dead_code)] // not dispatched yet: no call site in CredentialsDispatcher.tsx
    pub(crate) fn cred_copilot_seat(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let title: SharedString = get_text(self.lang(), K::ProviderOptionsTitle).into();
        let label: SharedString = get_text(self.lang(), K::CopilotSeatCreditTitle).into();
        let helper: SharedString = get_text(self.lang(), K::CopilotSeatCreditHelper).into();
        let saved = self.settings.seat_credit_entitlement(id);
        let key = format!("copilot-seat:{}", id.cli_name());
        let input = self.prov_field(
            &key,
            "".into(),
            false,
            || saved.map(|v| format!("{v}")).unwrap_or_default(),
            move |this, text, cx| {
                let text = text.trim();
                let value = if text.is_empty() {
                    None
                } else {
                    match text.parse::<f64>() {
                        Ok(v) if v.is_finite() && v > 0.0 => Some(v),
                        _ => {
                            eprintln!(
                                "settings: copilot seat credit: not a number above zero, not saved"
                            );
                            return;
                        }
                    }
                };
                this.update(cx, |s| {
                    if let Err(e) = s.set_seat_credit_entitlement(id, value) {
                        eprintln!("settings: copilot seat credit: {e}");
                    }
                });
            },
            cx,
        );
        let control = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(input)
            .child(cred_caption(helper))
            .into_any_element();
        SettingsView::group(
            Some(title),
            vec![SettingsView::field(label, None, control)],
            None,
        )
    }
}
