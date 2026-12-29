//! Ported: the enable toggle (ProviderEnabled), the refresh button (ActionRefresh, refreshes all providers because
//! GPUI has no per-provider refresh), and the Source, Updated, Account and Plan rows. Account is hidden when
//! hide_personal_info is on, as in Tauri; otherwise it is the email, else the seed's organization. AuthType comes from
//! the seed when it carries one; with no auth type the row is omitted, as in Tauri. The header (title, subtitle) lives in providers_pane.rs.

use super::*;
use crate::KeyboardFocus;
use crate::model::{provider_detail, relative_updated};
use gpui::Hsla;

/// A value row: the text on the right side of the field.
fn value_text(pal: crate::theme::Palette, text: String) -> AnyElement {
    div()
        .text_size(px(12.0))
        .text_color(rgb(pal.text))
        .child(text)
        .into_any_element()
}

/// Tauri hideOpenAiApiProjectId: mask the project part of "Admin API: x" or "Project: x".
fn hide_openai_project(value: &str, hide: bool) -> String {
    if !hide {
        return value.to_string();
    }
    let Some(colon) = value.find(':') else {
        return value.to_string();
    };
    let (head, rest) = value.split_at(colon);
    let head_key = head.trim().to_ascii_lowercase();
    if head_key != "admin api" && head_key != "project" {
        return value.to_string();
    }
    let rest = &rest[1..];
    if rest.trim().is_empty() {
        return value.to_string();
    }
    let spaces = rest.len() - rest.trim_start().len();
    format!(
        "{}:{}\u{2022}\u{2022}\u{2022}\u{2022}",
        head,
        &rest[..spaces]
    )
}

impl SettingsView {
    pub(crate) fn prov_identity(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let cli = id.cli_name();
        let entry = self.providers.providers.iter().find(|p| p.id == cli);
        let hide = self.settings.hide_personal_info;
        let enabled = self.settings.enabled_providers.contains(cli);

        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(SettingsView::field_in(
            pal,
            self.t(K::ProviderEnabled),
            None,
            self.provider_enable_toggle(cli, enabled, cx),
        ));
        rows.push(SettingsView::field_in(
            pal,
            self.t(K::ActionRefresh),
            None,
            SettingsView::button_in(
                pal,
                "prov-identity-refresh",
                self.t(K::ActionRefresh),
                false,
            )
            .on_press(cx.listener(|_, _, _, cx| crate::refresh_all(cx)))
            .into_any_element(),
        ));

        if let Some(entry) = entry {
            let source = entry.source_label.trim();
            if !source.is_empty() {
                rows.push(SettingsView::field_in(
                    pal,
                    self.t(K::Source),
                    None,
                    value_text(pal, source.to_string()),
                ));
            }
            if let Some(updated) = entry.updated_at {
                let now = chrono::Utc::now().timestamp() as f64;
                let text = relative_updated(Some(updated), now, self.lang());
                rows.push(SettingsView::field_in(
                    pal,
                    self.t(K::Updated),
                    None,
                    value_text(pal, text),
                ));
            }
            if !hide {
                // Email first, then the seed's organization (Tauri: email || organization).
                let account = entry
                    .email
                    .as_deref()
                    .filter(|e| !e.trim().is_empty())
                    .map(str::to_string)
                    .or_else(|| {
                        provider_detail(cli)
                            .and_then(|d| d.organization)
                            .filter(|o| !o.trim().is_empty())
                    });
                if let Some(account) = account {
                    rows.push(SettingsView::field_in(
                        pal,
                        self.t(K::Account),
                        None,
                        value_text(pal, account),
                    ));
                }
            }
            if let Some(plan) = entry.plan.as_deref().filter(|p| !p.trim().is_empty()) {
                let plan = if cli == "claude" && plan == "default_claude_ai" {
                    self.t(K::ProviderPlanClaudeAi).to_string()
                } else if cli == "openaiapi" {
                    hide_openai_project(plan, hide)
                } else {
                    plan.to_string()
                };
                rows.push(SettingsView::field_in(
                    pal,
                    self.t(K::Plan),
                    None,
                    value_text(pal, plan),
                ));
            }
            let auth = provider_detail(cli)
                .and_then(|d| d.auth_type)
                .filter(|a| !a.trim().is_empty());
            if let Some(auth) = auth {
                rows.push(SettingsView::field_in(
                    pal,
                    self.t(K::AuthType),
                    None,
                    value_text(pal, auth),
                ));
            }
        }

        SettingsView::group_in(pal, None, rows, None)
    }

    /// The per-provider enable switch. toggle() takes a plain fn pointer and cannot capture the
    /// provider, so this copies its pill and binds the provider id in the listener.
    fn provider_enable_toggle(
        &self,
        cli: &'static str,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pal = self.pal;
        let track: Hsla = if on {
            rgb(pal.accent).into()
        } else {
            pal.tint(0.16)
        };
        let knob: Hsla = if on {
            rgb(pal.ink).into()
        } else {
            rgb(pal.control).into()
        };
        div()
            .id("prov-identity-enabled")
            .focus_ring(pal.accent)
            .role(Role::Switch)
            .aria_label(self.t(K::ProviderEnabled))
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .flex_none()
            .relative()
            .w(px(32.0))
            .h(px(18.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(track)
            .bg(track)
            .child(
                div()
                    .absolute()
                    .top(px(1.0))
                    .left(px(if on { 15.0 } else { 1.0 }))
                    .size(px(14.0))
                    .rounded_full()
                    .bg(knob),
            )
            .on_press(cx.listener(move |this, _, _, cx| {
                let enable = !on;
                this.update(cx, |s| {
                    if enable {
                        s.enabled_providers.insert(cli.to_string());
                    } else {
                        s.enabled_providers.remove(cli);
                    }
                });
                if enable {
                    if let Some(id) = ProviderId::from_cli_name(cli) {
                        crate::provider_enabled_during_round(cx, id);
                    }
                    crate::refresh_all(cx);
                } else {
                    // Same as tray.rs: drop the card, then refresh the rest.
                    crate::store(cx).update(cx, |s, cx| {
                        s.providers.retain(|p| p.id != cli);
                        cx.notify();
                    });
                    crate::refresh_all(cx);
                }
            }))
            .into_any_element()
    }
}
