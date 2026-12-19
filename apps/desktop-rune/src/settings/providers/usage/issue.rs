//! Issue notice for a failed fetch: the error, its state label, the copy button and the details
//! toggle (GPUI issue_notice.rs; Tauri ProviderIssueNotice.tsx).

use codexbar::core::{PersonalInfoRedactor, ProviderId, ProviderStateKind};
use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{ClipboardContent, El, Tx, col, row, text};
use serde_json::Value;

use super::snapshot;
use crate::settings::SettingsWin;
use crate::settings::ui;

pub fn notice(s: &SettingsWin, id: ProviderId, snap: &Value) -> Option<El> {
    let raw = error_text(snap)?;
    let kind = snap
        .get("errorState")
        .and_then(|state| serde_json::from_value::<ProviderStateKind>(state.clone()).ok())
        .unwrap_or(ProviderStateKind::Unknown);
    let pal = ui::pal();
    let usage = &s.panes.providers.usage;
    let expanded = details_shown(usage.details_shown, s.settings.hide_personal_info);
    let copy_label = s.t(if usage.copied {
        K::PanelCopied
    } else {
        K::ActionCopyError
    });
    let title = text(s.tf(K::ProviderLastFetchFailedTitle, &[id.display_name()]))
        .font(TextStyle::new(12.0, 600.0))
        .color(pal.error);
    let header = row().gap(8.0).center_y().child(title).child(ui::button(
        "provider-issue-copy",
        &copy_label,
        false,
        copy_error,
    ));
    let mut body = col().gap(6.0).child(header).child(
        text(s.t(state_label_key(kind)))
            .font(TextStyle::new(12.0, 400.0))
            .color(pal.text),
    );
    if !expanded {
        body = body.child(
            text(s.t(K::ProviderIssuePrivacySafeDetail))
                .font(TextStyle::new(11.0, 400.0))
                .color(pal.text_2)
                .wrap(),
        );
    }
    let toggle_key = if expanded {
        K::ProviderHideDetails
    } else {
        K::ProviderShowDetails
    };
    body = body.child(ui::button(
        "provider-issue-toggle",
        &s.t(toggle_key),
        false,
        toggle_details,
    ));
    if expanded {
        let full = shown_error(s.settings.hide_personal_info, raw).replace(['\r', '\n'], " ");
        body = body.child(
            text(full)
                .font(TextStyle::new(11.0, 400.0))
                .color(pal.text_2)
                .wrap(),
        );
    }
    Some(ui::group("provider-issue-notice", None, vec![body], None))
}

/// The trimmed fetch error, or None when the snapshot has no error.
pub(super) fn error_text(snap: &Value) -> Option<&str> {
    snap.get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|e| !e.is_empty())
}

/// Hide Personal Info redacts emails in the shown and copied error text.
fn shown_error(hide_personal_info: bool, raw: &str) -> String {
    PersonalInfoRedactor::hide_emails_in_text(Some(raw), hide_personal_info)
        .unwrap_or_else(|| raw.to_string())
}

/// None follows Hide Personal Info (GPUI default_details_shown): shown unless personal info is hidden.
fn details_shown(choice: Option<bool>, hide_personal_info: bool) -> bool {
    choice.unwrap_or(!hide_personal_info)
}

fn state_label_key(kind: ProviderStateKind) -> K {
    match kind {
        ProviderStateKind::Ready => K::ProviderStatusOk,
        ProviderStateKind::NeedsAuthentication => K::ProviderIssueAuthRequired,
        ProviderStateKind::ExpiredSession => K::ProviderIssueSessionExpired,
        ProviderStateKind::LocalRuntimeOffline => K::ProviderIssueLocalRuntimeOffline,
        ProviderStateKind::Unknown => K::ProviderIssueUnknown,
    }
}

fn copy_error(s: &mut SettingsWin, tx: &mut Tx) {
    let Some(id) = s.provider else {
        return;
    };
    let Some(raw) = snapshot(s, id).and_then(error_text) else {
        return;
    };
    let payload = shown_error(s.settings.hide_personal_info, raw);
    tx.copy_rich(ClipboardContent::new(payload));
    s.panes.providers.usage.copied = true;
}

fn toggle_details(s: &mut SettingsWin, _tx: &mut Tx) {
    let expanded = details_shown(
        s.panes.providers.usage.details_shown,
        s.settings.hide_personal_info,
    );
    s.panes.providers.usage.details_shown = Some(!expanded);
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
        assert!(details_shown(None, false));
        assert!(!details_shown(None, true));
        assert!(!details_shown(Some(false), false));
        assert!(details_shown(Some(true), true));
    }
}
