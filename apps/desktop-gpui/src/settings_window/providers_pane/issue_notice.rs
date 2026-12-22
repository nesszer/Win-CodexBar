//! Tauri: surfaces/settings/providers/ProviderIssueNotice.tsx.
//! Ported: the title line, the copy button, the state-label preview (from the provider's
//! error_state), the privacy-safe detail line while collapsed, the Show/Hide details toggle
//! (per provider, kept in a thread_local; hidden by default when hide_personal_info is on),
//! and the error text with emails hidden under hide_personal_info.
//! The copy button reads "Copied" for 900 ms after a click, as in Tauri.
use super::*;
use codexbar::core::{PersonalInfoRedactor, ProviderStateKind};
use gpui::ClipboardItem;
use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// Show/Hide details choices made this session. A missing entry uses the default.
    static DETAILS_SHOWN: RefCell<HashMap<ProviderId, bool>> = RefCell::new(HashMap::new());
    /// The provider whose copy button shows "Copied", with a click counter so an
    /// older timer does not clear a newer click.
    static COPIED: RefCell<Option<(ProviderId, u64)>> = const { RefCell::new(None) };
}

const COPIED_FOR: std::time::Duration = std::time::Duration::from_millis(900);

/// Locale key for the state-label preview (Tauri describeProviderState labelKey).
fn state_label_key(kind: ProviderStateKind) -> K {
    match kind {
        ProviderStateKind::Ready => K::ProviderStatusOk,
        ProviderStateKind::NeedsAuthentication => K::ProviderIssueAuthRequired,
        ProviderStateKind::ExpiredSession => K::ProviderIssueSessionExpired,
        ProviderStateKind::LocalRuntimeOffline => K::ProviderIssueLocalRuntimeOffline,
        ProviderStateKind::Unknown => K::ProviderIssueUnknown,
    }
}

/// Details start hidden when personal info is hidden, and shown otherwise.
fn default_details_shown(hide_personal_info: bool) -> bool {
    !hide_personal_info
}

fn details_shown(id: ProviderId, hide_personal_info: bool) -> bool {
    DETAILS_SHOWN.with(|m| {
        m.borrow()
            .get(&id)
            .copied()
            .unwrap_or(default_details_shown(hide_personal_info))
    })
}

fn toggle_details(id: ProviderId, hide_personal_info: bool) {
    let next = !details_shown(id, hide_personal_info);
    DETAILS_SHOWN.with(|m| {
        m.borrow_mut().insert(id, next);
    });
}

impl SettingsView {
    pub(crate) fn prov_issue_notice(
        &self,
        id: ProviderId,
        error: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = crate::theme::current();
        let name = id.display_name();
        let hide = self.settings.hide_personal_info;
        let title = format_locale(self.lang(), K::ProviderLastFetchFailedTitle, &[name]);
        let kind = self
            .providers
            .providers
            .iter()
            .find(|p| p.id == id.cli_name())
            .map(|p| p.error_state)
            .unwrap_or(ProviderStateKind::Unknown);
        let preview = self.t(state_label_key(kind));
        // Copy the same masked text that is shown, so hidden emails stay hidden.
        let shown =
            PersonalInfoRedactor::hide_emails_in_text(Some(&error), hide).unwrap_or_default();
        let copy_text = format!("{name}: {shown}");
        let copied = COPIED.with(|c| c.borrow().is_some_and(|(p, _)| p == id));
        let label = if copied {
            self.t(K::PanelCopied)
        } else {
            self.t(K::ActionCopyError)
        };
        let copy = Self::button("prov-issue-copy", label, false).on_press(cx.listener(
            move |_, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_text.clone()));
                let n = COPIED.with(|c| {
                    let n = c.borrow().map_or(0, |(_, n)| n + 1);
                    *c.borrow_mut() = Some((id, n));
                    n
                });
                cx.notify();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(COPIED_FOR).await;
                    COPIED.with(|c| {
                        if c.borrow().is_some_and(|(_, m)| m == n) {
                            *c.borrow_mut() = None;
                        }
                    });
                    this.update(cx, |_, cx| cx.notify()).ok();
                })
                .detach();
            },
        ));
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

        let expanded = details_shown(id, hide);
        let toggle_label = self.t(if expanded {
            K::ProviderHideDetails
        } else {
            K::ProviderShowDetails
        });
        let toggle = Self::button("prov-issue-details", toggle_label, false).on_press(cx.listener(
            move |_, _, _, cx| {
                toggle_details(id, hide);
                cx.notify();
            },
        ));

        let mut column = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(white(0.1))
            .bg(white(0.04))
            .child(header)
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(t.text))
                    .child(preview),
            );
        if !expanded {
            column = column.child(
                div()
                    .text_size(px(11.0))
                    .text_color(white(0.6))
                    .child(self.t(K::ProviderIssuePrivacySafeDetail)),
            );
        }
        column = column.child(toggle);
        if expanded {
            column = column.child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(t.error_row))
                    .child(SharedString::from(shown.replace(['\r', '\n'], " "))),
            );
        }
        column
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_label_maps_each_kind() {
        assert!(matches!(
            state_label_key(ProviderStateKind::Ready),
            K::ProviderStatusOk
        ));
        assert!(matches!(
            state_label_key(ProviderStateKind::NeedsAuthentication),
            K::ProviderIssueAuthRequired
        ));
        assert!(matches!(
            state_label_key(ProviderStateKind::ExpiredSession),
            K::ProviderIssueSessionExpired
        ));
        assert!(matches!(
            state_label_key(ProviderStateKind::LocalRuntimeOffline),
            K::ProviderIssueLocalRuntimeOffline
        ));
        assert!(matches!(
            state_label_key(ProviderStateKind::Unknown),
            K::ProviderIssueUnknown
        ));
    }

    #[test]
    fn details_default_hidden_only_when_personal_info_hidden() {
        assert!(!default_details_shown(true));
        assert!(default_details_shown(false));
    }
}
