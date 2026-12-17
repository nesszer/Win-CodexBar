//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/QuotaWarningsSection.tsx (184 lines).
//! The mode selects are ported and save per window. The high and critical thresholds are number inputs in
//! Tauri; this pane has no FocusHandle for them, so they are read-only. The notification markers toggle is
//! not part of this Tauri section, so it is not ported here.
use super::*;

type PickFn = fn(&mut SettingsView, &str, &mut Context<SettingsView>);

fn pick_session(this: &mut SettingsView, v: &str, cx: &mut Context<SettingsView>) {
    set_quota_mode(this, "session", v, cx);
}

fn pick_weekly(this: &mut SettingsView, v: &str, cx: &mut Context<SettingsView>) {
    set_quota_mode(this, "weekly", v, cx);
}

/// Writes one window's mode. Each write replaces only that window, so the other window is kept.
/// global: clears the window. custom: enables it, keeping its thresholds or using the global ones.
/// off: disables it, keeping its thresholds.
fn set_quota_mode(
    this: &mut SettingsView,
    window: &str,
    mode: &str,
    cx: &mut Context<SettingsView>,
) {
    let Some(id) = this
        .nav
        .provider
        .as_deref()
        .and_then(ProviderId::from_cli_name)
    else {
        return;
    };
    this.update(cx, |s| {
        let high_default = s.high_usage_threshold;
        let critical_default = s.critical_usage_threshold;
        let mut all = s.quota_warnings(id);
        let Some(w) = all.window_mut(window) else {
            return;
        };
        match mode {
            "off" => w.enabled = Some(false),
            "custom" => {
                w.enabled = Some(true);
                w.high = Some(w.high.unwrap_or(high_default).clamp(0.0, 100.0).round());
                w.critical = Some(
                    w.critical
                        .unwrap_or(critical_default)
                        .clamp(0.0, 100.0)
                        .round(),
                );
            }
            _ => {
                w.enabled = None;
                w.high = None;
                w.critical = None;
            }
        }
        s.set_quota_warnings(id, all);
    });
}

fn quota_readonly(value: String) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().text_color(rgb(TEXT)).child(SharedString::from(value)))
        .child(
            div()
                .text_color(rgb(TEXT_2))
                .child("Not ported to GPUI yet."),
        ) // TODO locale
        .into_any_element()
}

impl SettingsView {
    pub(crate) fn prov_quota_warnings(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let quota = self.settings.quota_warnings(id);
        let notify = self.settings.show_notifications;
        let markers = self.settings.quota_warning_markers_visible;
        let live = notify || markers;
        let high_default = self.settings.high_usage_threshold;
        let critical_default = self.settings.critical_usage_threshold;

        let footer_key = if notify {
            K::QuotaWarningProviderInherits
        } else if markers {
            K::QuotaWarningProviderMarkersOnly
        } else {
            K::QuotaWarningProviderDisabled
        };
        let footer = div()
            .text_color(rgb(TEXT_2))
            .child(self.t(footer_key))
            .into_any_element();

        let windows: [(&str, K, &'static str, PickFn); 2] = [
            (
                "session",
                K::ProviderSessionLabel,
                "quota-session-mode",
                pick_session,
            ),
            (
                "weekly",
                K::ProviderWeeklyLabel,
                "quota-weekly-mode",
                pick_weekly,
            ),
        ];
        let mut fields: Vec<AnyElement> = Vec::new();
        for (name, label, select_id, pick) in windows {
            let Some(w) = quota.window(name) else {
                continue;
            };
            let mode = if w.enabled == Some(false) {
                "off"
            } else if w.is_global() {
                "global"
            } else {
                "custom"
            };
            let options: Vec<(String, SharedString)> = vec![
                ("global".to_string(), self.t(K::QuotaWarningGlobal)),
                ("custom".to_string(), self.t(K::QuotaWarningCustom)),
                ("off".to_string(), self.t(K::QuotaWarningOff)),
            ];
            let control = self.select(select_id, options, mode, pick, cx);
            fields.push(Self::field(self.t(label), None, control));
            match mode {
                "global" => {
                    let value = format!("{:.0}% / {:.0}%", high_default, critical_default);
                    fields.push(Self::field(
                        self.t(K::QuotaWarningInherited),
                        None,
                        quota_readonly(value),
                    ));
                }
                "custom" => {
                    let high = w.high.unwrap_or(high_default);
                    let critical = w.critical.unwrap_or(critical_default);
                    fields.push(Self::field(
                        self.t(K::QuotaWarningWarning),
                        None,
                        quota_readonly(format!("{:.0}%", high)),
                    ));
                    fields.push(Self::field(
                        self.t(K::QuotaWarningCritical),
                        None,
                        quota_readonly(format!("{:.0}%", critical)),
                    ));
                }
                _ => {}
            }
        }

        Self::group(Some(self.t(K::QuotaWarningsTitle)), fields, Some(footer))
            .when(!live, |d| d.opacity(0.62))
    }
}
