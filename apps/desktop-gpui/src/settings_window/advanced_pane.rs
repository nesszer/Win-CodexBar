//! Advanced pane (apps/desktop-tauri/src/surfaces/settings/tabs/AdvancedTab.tsx).
//! Ported: the privacy and keychain toggles, PowerToys pipe, CLI usage sharing,
//! the proxy enable toggle, the saved-password Clear button, the Diagnostics copy
//! (diagnostics.rs), and the HTTP server section (http_server.rs): enable switch,
//! status, dashboard copy, editable bind, port, cache, timeout and identity, masked
//! token with Show/Hide, plain-HTTP switch, one Apply path, and the corrupt-file
//! Overwrite/Cancel confirm. Still captioned "Not ported to GPUI yet.": text values
//! (Codex log dirs, proxy URL and user, proxy password) and the HTTP token Generate
//! button (blocked: no codexbar:: generator; see http_server.rs).
use super::*;

mod diagnostics;
pub(crate) mod http_server;

pub(crate) struct AdvancedState {
    http: http_server::HttpServerUi,
    diagnostics_copied: bool,
}

impl AdvancedState {
    pub(crate) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self {
            http: http_server::HttpServerUi::load(cx),
            diagnostics_copied: false,
        }
    }
}

fn caption() -> Div {
    div()
        .text_size(px(12.0))
        .text_color(rgb(crate::theme::current().text_2))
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
                .text_color(rgb(if dim {
                    crate::theme::current().text_2
                } else {
                    crate::theme::current().text
                }))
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

    /// Copies the same report as the Tauri get_safe_diagnostics command.
    fn advanced_copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let log_path = codexbar::logging::log_file_path();
        let log_tail = codexbar::logging::read_log_tail();
        let report = diagnostics::diagnostics_report(
            diagnostics::channel_label(&self.settings.update_channel),
            log_path.as_deref(),
            log_tail.as_deref(),
            self.lang(),
        );
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(report));
        self.advanced.diagnostics_copied = true;
        cx.notify();
    }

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

        let http_group = self.advanced_http_group(cx);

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

        // Diagnostics (copy builds the same report as the Tauri get_safe_diagnostics command)
        let diagnostics_footer = self.advanced.diagnostics_copied.then(|| {
            div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text_2))
                .child(self.t(K::DiagnosticsCopied))
                .into_any_element()
        });
        let copy = Self::button(
            "advanced-diagnostics-copy",
            self.t(K::DiagnosticsCopyButton),
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| this.advanced_copy_diagnostics(cx)));
        let diagnostics = Self::group(
            Some(self.t(K::DiagnosticsSectionHeading)),
            vec![div().py(px(6.0)).child(copy).into_any_element()],
            diagnostics_footer,
        );

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .child(privacy)
            .child(codex_logs)
            .child(integrations)
            .child(http_group)
            .child(proxy)
            .child(diagnostics)
    }
}
