//! Advanced pane (apps/desktop-tauri/src/surfaces/settings/tabs/AdvancedTab.tsx).
//! Ported: the privacy and keychain toggles, PowerToys pipe, CLI usage sharing,
//! the proxy enable toggle and the saved-password Clear button. Text values
//! (Codex log dirs, proxy URL and user, proxy password) show read-only, because
//! GPUI here has no text field. The HTTP server section and diagnostics copy
//! need Tauri-only pieces. Each of those says "Not ported to GPUI yet.".
use super::*;

pub(crate) struct AdvancedState {}

impl AdvancedState {
    pub(crate) fn new(_cx: &mut Context<SettingsView>) -> Self {
        Self {}
    }
}

/// A row that names a control GPUI can't drive yet.
fn stub(label: SharedString) -> AnyElement {
    div()
        .py(px(10.0))
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(div().text_size(px(13.0)).child(label))
        .child(caption())
        .into_any_element()
}

fn caption() -> Div {
    div()
        .text_size(px(12.0))
        .text_color(rgb(TEXT_2))
        .child("Not ported to GPUI yet.")
}

/// A value shown without an editor, with the not-ported caption under it.
fn read_only(value: SharedString, dim: bool) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(if dim { TEXT_2 } else { TEXT }))
                .child(value),
        )
        .child(caption())
        .into_any_element()
}

fn badge(label: SharedString) -> Div {
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(white(0.12))
        .text_size(px(11.0))
        .child(label)
}

/// Shows "-" for an empty value.
fn shown(value: &str) -> SharedString {
    let value = value.trim();
    if value.is_empty() {
        SharedString::from("-")
    } else {
        SharedString::from(value.to_string())
    }
}

impl SettingsView {
    pub(crate) fn advanced_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn advanced_pane(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.settings;
        let keychain_off = s.disable_keychain_access;
        let proxy_on = s.http_proxy_enabled;
        let password_saved = !s.http_proxy_password.is_empty();

        // Privacy
        let privacy_footer = keychain_off.then(|| {
            div()
                .child(self.t(K::CredentialAccessFooter))
                .into_any_element()
        });
        let privacy = Self::group(
            Some(self.t(K::PrivacyTitle)),
            vec![
                Self::field(
                    self.t(K::HidePersonalInfo),
                    Some(self.t(K::HidePersonalInfoHelper)),
                    self.toggle(
                        "advanced-hide-personal-info",
                        s.hide_personal_info,
                        |this, on, cx| this.update(cx, |s| s.hide_personal_info = on),
                        cx,
                    ),
                ),
                Self::field(
                    self.t(K::DisableAllKeychainLabel),
                    Some(self.t(K::DisableAllKeychainHelper)),
                    self.toggle(
                        "advanced-disable-keychain",
                        s.disable_keychain_access,
                        |this, on, cx| this.update(cx, |s| s.disable_keychain_access = on),
                        cx,
                    ),
                ),
            ],
            privacy_footer,
        );

        // Codex local logs (the directory list is read-only here)
        let codex_dirs = if s.codex_custom_sessions_dirs.is_empty() {
            SharedString::from("-")
        } else {
            SharedString::from(s.codex_custom_sessions_dirs.join("; "))
        };
        let codex_logs = Self::group(
            Some(self.t(K::CodexLocalLogsTitle)),
            vec![Self::field(
                self.t(K::CodexLogPathsLabel),
                Some(self.t(K::CodexLogPathsHelper)),
                read_only(codex_dirs, false),
            )],
            Some(
                div()
                    .child(self.t(K::CodexLocalLogsCaption))
                    .into_any_element(),
            ),
        );

        // Local integrations
        let integrations = Self::group(
            Some(self.t(K::SectionLocalIntegrations)),
            vec![
                Self::field(
                    self.t(K::PowerToysPipeLabel),
                    Some(self.t(K::PowerToysPipeHelper)),
                    self.toggle(
                        "advanced-powertoys-pipe",
                        s.powertoys_status_pipe_enabled,
                        |this, on, cx| this.update(cx, |s| s.powertoys_status_pipe_enabled = on),
                        cx,
                    ),
                ),
                Self::field(
                    self.t(K::ShareUsageWithCliLabel),
                    Some(self.t(K::ShareUsageWithCliHelper)),
                    self.toggle(
                        "advanced-share-usage-cli",
                        s.share_usage_with_cli,
                        |this, on, cx| this.update(cx, |s| s.share_usage_with_cli = on),
                        cx,
                    ),
                ),
            ],
            None,
        );

        // HTTP server (Tauri-only section)
        let http_server = Self::group(
            Some(self.t(K::HttpServerTitle)),
            vec![stub(self.t(K::HttpServerEnableLabel))],
            None,
        );

        // Network proxy
        let password_control = {
            let mut row = div().flex().items_center().gap(px(8.0));
            if password_saved {
                row = row.child(badge(self.t(K::NetworkProxyPasswordSaved)));
                let clear = Self::button(
                    "advanced-proxy-password-clear",
                    self.t(K::NetworkProxyPasswordClear),
                    false,
                );
                let clear = if proxy_on {
                    clear.on_click(cx.listener(|this, _, _, cx| {
                        this.update(cx, |s| s.http_proxy_password.clear())
                    }))
                } else {
                    clear
                };
                row = row.child(clear);
            }
            div()
                .flex()
                .flex_col()
                .items_end()
                .gap(px(2.0))
                .child(row)
                .child(caption())
                .into_any_element()
        };
        let proxy = Self::group(
            Some(self.t(K::NetworkProxyTitle)),
            vec![
                Self::field(
                    self.t(K::NetworkProxyEnableLabel),
                    Some(self.t(K::NetworkProxyEnableHelper)),
                    self.toggle(
                        "advanced-proxy-enabled",
                        s.http_proxy_enabled,
                        |this, on, cx| this.update(cx, |s| s.http_proxy_enabled = on),
                        cx,
                    ),
                ),
                Self::field(
                    self.t(K::NetworkProxyUrlLabel),
                    Some(self.t(K::NetworkProxyUrlHelper)),
                    read_only(shown(&s.http_proxy_url), !proxy_on),
                ),
                Self::field(
                    self.t(K::NetworkProxyUserLabel),
                    None,
                    read_only(shown(&s.http_proxy_username), !proxy_on),
                ),
                Self::field(
                    self.t(K::NetworkProxyPasswordLabel),
                    Some(self.t(K::NetworkProxyPasswordHelper)),
                    password_control,
                ),
            ],
            Some(
                div()
                    .child(self.t(K::NetworkProxyCaption))
                    .into_any_element(),
            ),
        );

        // Diagnostics (copy reads the Tauri-only get_safe_diagnostics command)
        let diagnostics = Self::group(
            Some(self.t(K::DiagnosticsSectionHeading)),
            vec![stub(self.t(K::DiagnosticsCopyButton))],
            None,
        );

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(privacy)
            .child(codex_logs)
            .child(integrations)
            .child(http_server)
            .child(proxy)
            .child(diagnostics)
    }
}
