//! Tauri: credentials/CopilotSeatCreditOptions.tsx. Shows the saved seat-credit entitlement.
//! Ported: title, label, editable number box, helper text. Enter and blur both save (empty clears);
//! a value that is not a number above zero is not saved and shows the invalid-value line.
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
        let error_key = key.clone();
        let commit = std::rc::Rc::new(
            move |this: &mut SettingsView, text: String, cx: &mut Context<SettingsView>| {
                let text = text.trim().to_string();
                let value = if text.is_empty() {
                    None
                } else {
                    match text.parse::<f64>() {
                        Ok(v) if v.is_finite() && v > 0.0 => Some(v),
                        _ => {
                            let msg = get_text(this.lang(), K::CopilotSeatCreditInvalid);
                            this.prov_error_set(&error_key, Some(msg));
                            cx.notify();
                            return;
                        }
                    }
                };
                this.prov_error_set(&error_key, None);
                this.update(cx, |s| {
                    if let Err(e) = s.set_seat_credit_entitlement(id, value) {
                        eprintln!("settings: copilot seat credit: {e}");
                    }
                });
            },
        );
        let on_enter = commit.clone();
        let input = self.prov_field(
            &key,
            "".into(),
            false,
            || saved.map(|v| format!("{v}")).unwrap_or_default(),
            move |this, text: String, cx| on_enter(this, text, cx),
            cx,
        );
        let on_blur = commit.clone();
        self.prov_field_on_blur(
            &key,
            move |this, text: String, cx| on_blur(this, text, cx),
            cx,
        );
        let mut control = div().flex().flex_col().gap(px(4.0)).child(input);
        if let Some(error) = self.prov_error(&key) {
            control = control.child(error);
        }
        let control = control.child(cred_caption(helper)).into_any_element();
        SettingsView::group(
            Some(title),
            vec![SettingsView::field(label, None, control)],
            None,
        )
    }
}
