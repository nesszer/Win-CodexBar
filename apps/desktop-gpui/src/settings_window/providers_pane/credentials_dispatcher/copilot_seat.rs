//! Tauri: credentials/CopilotSeatCreditOptions.tsx. Shows the saved seat-credit entitlement.
//! The number input (commit on blur or Enter) is not wired yet.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    #[allow(dead_code)] // not dispatched yet: no call site in CredentialsDispatcher.tsx
    pub(crate) fn cred_copilot_seat(&self, id: ProviderId) -> Div {
        let title: SharedString = get_text(self.lang(), K::ProviderOptionsTitle).into();
        let label: SharedString = get_text(self.lang(), K::CopilotSeatCreditTitle).into();
        let shown = match self.settings.seat_credit_entitlement(id) {
            Some(v) => format!("{v}"),
            None => "—".to_string(),
        };
        SettingsView::group(
            Some(title),
            vec![
                SettingsView::field(label, None, cred_value(shown)),
                SettingsView::field("Input".into(), None, cred_not_ported()),
            ],
            None,
        )
    }
}
