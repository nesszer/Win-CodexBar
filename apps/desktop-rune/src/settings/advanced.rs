//! Advanced pane (apps/desktop-tauri AdvancedTab.tsx). Ported: privacy, local integrations, the
//! proxy enable switch with its saved-password badge and clear button, and the diagnostics copy.
//! Not ported (see the report): the Codex log paths, proxy URL, user and password text fields,
//! and the HTTP server section.

mod diagnostics;

use codexbar::locale::LocaleKey as K;
use rune::{Cx, El, col, row};
use rune_kit::{CopyButton, Kit};

use crate::settings::{SettingsWin, ui};

#[derive(Default)]
pub struct State {}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, _layer: &mut Vec<El>) -> El {
    let settings = &s.settings;
    let t = |key: K| s.t(key);

    let privacy_footer = settings
        .disable_keychain_access
        .then(|| ui::note(&t(K::CredentialAccessFooter)));
    let privacy = ui::group(
        "advanced-privacy",
        Some(t(K::PrivacyTitle).as_str()),
        vec![
            ui::field(
                "advanced-hide-personal-info-row",
                &t(K::HidePersonalInfo),
                Some(t(K::HidePersonalInfoHelper).as_str()),
                ui::toggle(
                    "advanced-hide-personal-info",
                    settings.hide_personal_info,
                    |w, on| w.update(|st| st.hide_personal_info = on),
                ),
            ),
            ui::field(
                "advanced-disable-keychain-row",
                &t(K::DisableAllKeychainLabel),
                Some(t(K::DisableAllKeychainHelper).as_str()),
                ui::toggle(
                    "advanced-disable-keychain",
                    settings.disable_keychain_access,
                    |w, on| w.update(|st| st.disable_keychain_access = on),
                ),
            ),
        ],
        privacy_footer,
    );

    let integrations = ui::group(
        "advanced-local-integrations",
        Some(t(K::SectionLocalIntegrations).as_str()),
        vec![
            ui::field(
                "advanced-powertoys-pipe-row",
                &t(K::PowerToysPipeLabel),
                Some(t(K::PowerToysPipeHelper).as_str()),
                ui::toggle(
                    "advanced-powertoys-pipe",
                    settings.powertoys_status_pipe_enabled,
                    |w, on| w.update(|st| st.powertoys_status_pipe_enabled = on),
                ),
            ),
            ui::field(
                "advanced-share-usage-cli-row",
                &t(K::ShareUsageWithCliLabel),
                Some(t(K::ShareUsageWithCliHelper).as_str()),
                ui::toggle(
                    "advanced-share-usage-cli",
                    settings.share_usage_with_cli,
                    |w, on| w.update(|st| st.share_usage_with_cli = on),
                ),
            ),
        ],
        None,
    );

    let password_saved = !settings.http_proxy_password.is_empty();
    let mut proxy_fields = vec![ui::field(
        "advanced-proxy-enabled-row",
        &t(K::NetworkProxyEnableLabel),
        Some(t(K::NetworkProxyEnableHelper).as_str()),
        ui::toggle(
            "advanced-proxy-enabled",
            settings.http_proxy_enabled,
            |w, on| w.update(|st| st.http_proxy_enabled = on),
        ),
    )];
    if password_saved {
        proxy_fields.push(
            row()
                .key("advanced-proxy-password-status")
                .gap(8.0)
                .center_y()
                .child(ui::note(&t(K::NetworkProxyPasswordSaved)))
                .child(ui::button(
                    "advanced-proxy-password-clear",
                    &t(K::NetworkProxyPasswordClear),
                    false,
                    |w, _tx| w.update(|st| st.http_proxy_password = String::new()),
                )),
        );
    }
    let proxy = ui::group(
        "advanced-network-proxy",
        Some(t(K::NetworkProxyTitle).as_str()),
        proxy_fields,
        Some(col().w_full().child(ui::note(&t(K::NetworkProxyCaption)))),
    );

    let diagnostics_copy = CopyButton::lazy(|s: &mut SettingsWin| Some(diagnostics::report(s)))
        .show_label(true)
        .label(t(K::DiagnosticsCopyButton))
        .copied_label(t(K::DiagnosticsCopied))
        .build(k);
    let diagnostics = ui::group(
        "advanced-diagnostics",
        Some(t(K::DiagnosticsSectionHeading).as_str()),
        vec![diagnostics_copy],
        None,
    );

    col()
        .key("advanced-pane")
        .gap(16.0)
        .child(privacy)
        .child(integrations)
        .child(proxy)
        .child(diagnostics)
}
