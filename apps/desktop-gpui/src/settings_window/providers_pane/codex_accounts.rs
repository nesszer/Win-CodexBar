//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/credentials/CodexAccountsSection.tsx (312 lines).
//! Partly ported. The read side is live: the hint, the empty state, each account's name (or "Account N"
//! when personal info is hidden), its usage line (plan and windows, used or left), and the
//! usage-unavailable text. The Tauri shell runs the actions (add, reauthenticate, switch, fetch,
//! remove, restart desktop) and shows the switch result and errors; GPUI has no bridge for them, so
//! each one is a captioned row, never a live or hidden control. The GPUI account model has no source
//! (ambient or managed) and no needs-authentication flag, so the source is captioned and
//! Reauthenticate is always listed as not ported.
use super::*;
use crate::accounts::{self, Account, Window};

const NOT_PORTED: &str = "Not ported to GPUI yet.";

/// A small caption line in the secondary text colour.
fn pane_caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(11.0))
        .text_color(rgb(TEXT_2))
        .child(text.into())
}

/// Action labels as inert chips, followed by the caption that says they are not wired in GPUI.
fn not_ported_actions(labels: Vec<SharedString>) -> Div {
    let mut chips = div().flex().flex_row().flex_wrap().gap(px(8.0));
    for label in labels {
        chips = chips.child(
            div()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(white(0.05))
                .text_size(px(12.0))
                .text_color(rgb(TEXT_2))
                .child(label),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .py(px(4.0))
        .child(chips)
        .child(pane_caption(NOT_PORTED))
}

impl SettingsView {
    pub(crate) fn prov_codex_accounts(&self, _id: ProviderId, _cx: &mut Context<Self>) -> Div {
        let sources = accounts::load(&self.settings, &self.providers.providers);
        let list: &[Account] = sources.as_ref().map_or(&[], |s| s.codex.as_slice());

        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(pane_caption(self.t(K::CodexAccountsHint)).into_any_element());
        rows.push(
            pane_caption(
                "Switch results, the restart-desktop prompt and errors appear after an action. Not ported to GPUI yet.",
            ) // TODO locale
            .into_any_element(),
        );
        if list.is_empty() {
            rows.push(
                not_ported_actions(vec![self.t(K::CodexAccountsAddButton)]).into_any_element(),
            );
        }
        match sources.as_ref() {
            // accounts::load returns nothing unless the merged-accounts setting is on.
            None => rows.push(
                pane_caption(
                    "The account list needs the merged-accounts setting, which is not ported to GPUI yet.",
                ) // TODO locale
                .into_any_element(),
            ),
            Some(_) if list.is_empty() => {
                rows.push(pane_caption(self.t(K::CodexAccountsEmpty)).into_any_element())
            }
            Some(_) => {
                for account in list {
                    rows.push(self.codex_account_card(account).into_any_element());
                }
            }
        }
        rows.push(not_ported_actions(vec![self.t(K::CodexAccountsAddButton)]).into_any_element());
        SettingsView::group(Some(self.t(K::CodexAccountsTitle)), rows, None)
    }

    /// One account: name, source caption, usage line, then its action labels.
    fn codex_account_card(&self, account: &Account) -> Div {
        let name: SharedString = if self.settings.hide_personal_info {
            match account.ordinal {
                Some(n) => {
                    let word = self.t(K::Account);
                    format!("{} {n}", word.trim()).into()
                }
                None => "••••".into(),
            }
        } else {
            account.label.trim().to_string().into()
        };
        let source = format!(
            "{} / {} · {}",
            self.t(K::CodexAccountsSourceAmbient),
            self.t(K::CodexAccountsSourceManaged),
            NOT_PORTED
        );
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .py(px(10.0))
            .flex_none()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(650.0))
                    .text_color(rgb(TEXT))
                    .child(name),
            )
            .child(pane_caption(source))
            .child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(white(0.05))
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_2))
                    .child(self.codex_usage_line(account)),
            )
            .child(not_ported_actions(vec![
                self.t(K::CodexAccountsReauthenticateButton),
                self.t(K::CodexAccountsFetchButton),
                self.t(K::CodexAccountsSwitchButton),
                self.t(K::CodexAccountsRemoveButton),
            ]))
    }

    /// Tauri's CodexUsagePill text: plan, then each window, joined by " · ".
    fn codex_usage_line(&self, account: &Account) -> SharedString {
        let mut parts: Vec<String> = Vec::new();
        if let Some(plan) = account.plan.as_deref().filter(|p| !p.is_empty()) {
            parts.push(plan.to_string());
        }
        for window in [&account.primary, &account.secondary].into_iter().flatten() {
            parts.push(self.codex_window_text(window));
        }
        if parts.is_empty() {
            self.t(K::CodexAccountsUsageUnavailable)
        } else {
            parts.join(" · ").into()
        }
    }

    /// One window: "<n>d" or "<n>h" when the window is a whole number of days or hours, then the
    /// percent used or left (Tauri's clamp, round and show_as_used rules).
    fn codex_window_text(&self, window: &Window) -> String {
        let used = window.used.round().clamp(0.0, 100.0) as i64;
        let pct = if self.settings.show_as_used {
            format!("{used}% {}", self.t(K::PanelUsedSuffix))
        } else {
            format!("{}% {}", 100 - used, self.t(K::PanelLeftSuffix))
        };
        match window.minutes.map(|m| m.round() as i64) {
            Some(m) if m > 0 && m % 1440 == 0 => format!("{}d {pct}", m / 1440),
            Some(m) if m > 0 && m % 60 == 0 => format!("{}h {pct}", m / 60),
            _ => pct,
        }
    }
}
