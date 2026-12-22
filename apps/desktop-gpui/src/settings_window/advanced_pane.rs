//! Advanced pane (apps/desktop-tauri/src/surfaces/settings/tabs/AdvancedTab.tsx).
//! Ported: the privacy (including error reporting) and keychain toggles, PowerToys pipe, CLI usage sharing, the
//! Codex log dirs, the proxy enable toggle, the proxy URL, user and password text boxes,
//! the Diagnostics copy (diagnostics.rs), and the HTTP server section (http_server.rs):
//! enable switch, status, dashboard copy, editable bind, port, cache, timeout and
//! identity, masked token with Show/Hide, plain-HTTP switch, one Apply path, and the
//! corrupt-file Overwrite/Cancel confirm.
//! Text boxes save on blur or Enter, as Tauri does. The proxy password is write-only:
//! never shown, only a saved badge, and Clear removes it. URL, user and password are not
//! editable while the proxy is off, as Tauri disables them; URL and user show their value.
//! The HTTP token Generate button lives in http_server.rs.
use super::*;

use crate::text_input::{TextInput, TextInputEvent};
use codexbar::settings::Settings;
use gpui::{Entity, Subscription};

mod diagnostics;
pub(crate) mod http_server;

pub(crate) struct AdvancedState {
    http: http_server::HttpServerUi,
    diagnostics_copied: bool,
    codex_dirs: Entity<TextInput>,
    proxy_url: Entity<TextInput>,
    proxy_username: Entity<TextInput>,
    proxy_password: Entity<TextInput>,
    // Kept alive for the life of the pane.
    _subs: Vec<Subscription>,
}

impl AdvancedState {
    pub(crate) fn new(cx: &mut Context<SettingsView>) -> Self {
        let mut lap = Instant::now();
        let s = Settings::load();
        paint_trace("advanced Settings::load", &mut lap);
        let codex_dirs = text_editor(
            s.codex_custom_sessions_dirs.join("; "),
            // Tauri placeholder (a path example, not translated).
            r"\\wsl.localhost\<distro>\home\<user>\.codex",
            false,
            cx,
        );
        // Tauri placeholder (a URL example, not translated).
        let proxy_url = text_editor(s.http_proxy_url.clone(), "http://127.0.0.1:7890", false, cx);
        let proxy_username = text_editor(s.http_proxy_username.clone(), "", false, cx);
        let proxy_password = text_editor(String::new(), "", true, cx);
        let subs = vec![
            on_commit(&codex_dirs, SettingsView::advanced_save_codex_dirs, cx),
            on_commit(&proxy_url, SettingsView::advanced_save_proxy_url, cx),
            on_commit(
                &proxy_username,
                SettingsView::advanced_save_proxy_username,
                cx,
            ),
            on_commit(
                &proxy_password,
                SettingsView::advanced_save_proxy_password,
                cx,
            ),
        ];
        Self {
            http: http_server::HttpServerUi::load(cx),
            diagnostics_copied: false,
            codex_dirs,
            proxy_url,
            proxy_username,
            proxy_password,
            _subs: subs,
        }
    }
}

/// A text box holding "text". Masked boxes draw every character as a bullet.
fn text_editor(
    text: String,
    placeholder: &'static str,
    masked: bool,
    cx: &mut Context<SettingsView>,
) -> Entity<TextInput> {
    cx.new(|cx| {
        TextInput::new(placeholder, cx)
            .masked(masked)
            .with_text(text)
    })
}

/// Runs "save" when the box loses focus or Enter is pressed (Tauri's onBlur and Enter).
fn on_commit(
    entity: &Entity<TextInput>,
    save: fn(&mut SettingsView, &mut Context<SettingsView>),
    cx: &mut Context<SettingsView>,
) -> Subscription {
    cx.subscribe(entity, move |this, _, ev: &TextInputEvent, cx| {
        if matches!(ev, TextInputEvent::Blur(_) | TextInputEvent::Submit(_)) {
            save(this, cx);
            cx.notify();
        }
    })
}

/// Splits the Codex log dirs box as Tauri does: on ";" or newline, trimmed, no empty
/// entries. An entry matching an earlier one (after "/" becomes "\" and case folds) is
/// dropped; the first spelling is kept.
fn parse_codex_dirs(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut dirs = Vec::new();
    for part in text.split([';', '\n']) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.replace('/', "\\").to_ascii_lowercase();
        if seen.insert(key) {
            dirs.push(trimmed.to_string());
        }
    }
    dirs
}

/// A value shown without an editor (a field the proxy switch has disabled).
fn plain_value(value: SharedString, dim: bool) -> AnyElement {
    div()
        .text_size(px(12.0))
        .text_color(rgb(if dim {
            crate::theme::current().text_2
        } else {
            crate::theme::current().text
        }))
        .child(value)
        .into_any_element()
}

/// A text box at the field's control width.
fn editor_box(entity: Entity<TextInput>) -> AnyElement {
    div().w(px(260.0)).child(entity).into_any_element()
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

    /// Saves the Codex log dirs on blur, then shows them in the stored form.
    fn advanced_save_codex_dirs(&mut self, cx: &mut Context<Self>) {
        let dirs = parse_codex_dirs(&self.advanced.codex_dirs.read(cx).text());
        let text = dirs.join("; ");
        self.update(cx, |s| s.codex_custom_sessions_dirs = dirs);
        self.advanced
            .codex_dirs
            .update(cx, |e, cx| e.set_text(text, cx));
    }

    /// Saves the proxy URL on blur when it changed. Trimmed, as in Tauri.
    fn advanced_save_proxy_url(&mut self, cx: &mut Context<Self>) {
        let next = self.advanced.proxy_url.read(cx).text().trim().to_string();
        if next != self.settings.http_proxy_url {
            let value = next.clone();
            self.update(cx, |s| s.http_proxy_url = value);
        }
        self.advanced
            .proxy_url
            .update(cx, |e, cx| e.set_text(next, cx));
    }

    /// Saves the proxy user on blur when it changed. Trimmed, as in Tauri.
    fn advanced_save_proxy_username(&mut self, cx: &mut Context<Self>) {
        let next = self
            .advanced
            .proxy_username
            .read(cx)
            .text()
            .trim()
            .to_string();
        if next != self.settings.http_proxy_username {
            let value = next.clone();
            self.update(cx, |s| s.http_proxy_username = value);
        }
        self.advanced
            .proxy_username
            .update(cx, |e, cx| e.set_text(next, cx));
    }

    /// Saves a typed password on blur or Enter, untrimmed, then empties the box. An empty
    /// box keeps the saved password, as in Tauri. The value is never displayed.
    fn advanced_save_proxy_password(&mut self, cx: &mut Context<Self>) {
        let draft = self.advanced.proxy_password.read(cx).text();
        if draft.is_empty() {
            return;
        }
        self.update(cx, |s| s.http_proxy_password = draft);
        self.advanced
            .proxy_password
            .update(cx, |e, cx| e.set_text("", cx));
    }

    /// Removes the saved proxy password and empties the box.
    fn advanced_clear_proxy_password(&mut self, cx: &mut Context<Self>) {
        self.update(cx, |s| s.http_proxy_password.clear());
        self.advanced
            .proxy_password
            .update(cx, |e, cx| e.set_text("", cx));
    }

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
                        self.t(K::HidePersonalInfo),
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
                        self.t(K::DisableAllKeychainLabel),
                        s.disable_keychain_access,
                        |this, on, cx| this.update(cx, |s| s.disable_keychain_access = on),
                        cx,
                    ),
                ),
                Self::field(
                    self.t(K::ErrorReportingLabel),
                    Some(self.t(K::ErrorReportingHelper)),
                    self.toggle(
                        "advanced-error-reporting",
                        self.t(K::ErrorReportingLabel),
                        s.error_reporting_enabled,
                        |this, on, cx| this.set_error_reporting(on, cx),
                        cx,
                    ),
                ),
            ],
            privacy_footer,
        );

        // Codex local logs
        let codex_logs = Self::group(
            Some(self.t(K::CodexLocalLogsTitle)),
            vec![Self::field(
                self.t(K::CodexLogPathsLabel),
                Some(self.t(K::CodexLogPathsHelper)),
                editor_box(self.advanced.codex_dirs.clone()),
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
                        self.t(K::PowerToysPipeLabel),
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
                        self.t(K::ShareUsageWithCliLabel),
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
        let url_value = if proxy_on {
            editor_box(self.advanced.proxy_url.clone())
        } else {
            plain_value(shown(&s.http_proxy_url), true)
        };
        let user_value = if proxy_on {
            editor_box(self.advanced.proxy_username.clone())
        } else {
            plain_value(shown(&s.http_proxy_username), true)
        };
        let password_control = {
            let mut col = div().flex().flex_col().items_end().gap(px(6.0));
            if proxy_on {
                col = col.child(editor_box(self.advanced.proxy_password.clone()));
            }
            if password_saved {
                let mut row = div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(badge(self.t(K::NetworkProxyPasswordSaved)));
                let clear = Self::button(
                    "advanced-proxy-password-clear",
                    self.t(K::NetworkProxyPasswordClear),
                    false,
                );
                let clear = if proxy_on {
                    clear.on_click(
                        cx.listener(|this, _, _, cx| this.advanced_clear_proxy_password(cx)),
                    )
                } else {
                    clear
                };
                row = row.child(clear);
                col = col.child(row);
            }
            col.into_any_element()
        };
        let proxy = Self::group(
            Some(self.t(K::NetworkProxyTitle)),
            vec![
                Self::field(
                    self.t(K::NetworkProxyEnableLabel),
                    Some(self.t(K::NetworkProxyEnableHelper)),
                    self.toggle(
                        "advanced-proxy-enabled",
                        self.t(K::NetworkProxyEnableLabel),
                        s.http_proxy_enabled,
                        |this, on, cx| this.update(cx, |s| s.http_proxy_enabled = on),
                        cx,
                    ),
                ),
                Self::field(
                    self.t(K::NetworkProxyUrlLabel),
                    Some(self.t(K::NetworkProxyUrlHelper)),
                    url_value,
                ),
                Self::field(self.t(K::NetworkProxyUserLabel), None, user_value),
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

#[cfg(test)]
mod codex_dirs_tests {
    use super::parse_codex_dirs;

    #[test]
    fn codex_dirs_split_trim_and_dedupe() {
        assert_eq!(
            parse_codex_dirs(" C:\\a ;\n\n; c:/A ; D:\\b "),
            vec!["C:\\a".to_string(), "D:\\b".to_string()]
        );
        assert!(parse_codex_dirs(" ; \n ").is_empty());
    }
}
