//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/QuotaWarningsSection.tsx (184 lines).
//! The mode selects are ported and save per window. Custom high and critical thresholds are text boxes
//! (shared TextInput) that save on every edit, on Enter and when focus leaves them, clamped to 0-100 and rounded as
//! Tauri does. Each box has "−" and "+" step buttons (1 point, saved per click) in place of Tauri's
//! NumberInput arrows. Tauri's NumberInput saves on every keystroke; the custom boxes do too, through
//! TextInput's on-change callback (text_input.rs), so each valid value is stored as it is typed.
//! The notification markers toggle is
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

/// Tauri's number reading for a threshold box: a number with an optional "%", clamped to 0-100
/// and rounded. None for empty text or anything that is not a finite number (Tauri ignores those too).
fn parse_threshold(text: &str) -> Option<f64> {
    let value = text
        .trim()
        .trim_end_matches('%')
        .trim()
        .parse::<f64>()
        .ok()?;
    value.is_finite().then(|| value.clamp(0.0, 100.0).round())
}

/// Tauri setThreshold: enable the window, keep the other threshold (or the global one),
/// write this one clamped to 0-100 and rounded. Text that is not a number is ignored.
fn set_threshold(
    this: &mut SettingsView,
    id: ProviderId,
    window: &str,
    field: &str,
    text: &str,
    cx: &mut Context<SettingsView>,
) {
    let Some(value) = parse_threshold(text) else {
        return;
    };
    this.update(cx, |s| {
        let high_default = s.high_usage_threshold;
        let critical_default = s.critical_usage_threshold;
        let mut all = s.quota_warnings(id);
        let Some(w) = all.window_mut(window) else {
            return;
        };
        w.enabled = Some(true);
        w.high = Some(w.high.unwrap_or(high_default));
        w.critical = Some(w.critical.unwrap_or(critical_default));
        if field == "high" {
            w.high = Some(value);
        } else {
            w.critical = Some(value);
        }
        s.set_quota_warnings(id, all);
    });
}

/// Per-keystroke save for a custom box (Tauri NumberInput onChange): each edit runs set_threshold.
fn live_save(
    view: gpui::WeakEntity<SettingsView>,
    id: ProviderId,
    window: String,
    part: String,
) -> impl Fn(String, &mut gpui::App) + 'static {
    move |text: String, cx: &mut gpui::App| {
        let _ = view.update(cx, |this, cx| {
            set_threshold(this, id, &window, &part, &text, cx)
        });
    }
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
            .text_color(rgb(crate::theme::current().text_2))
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
                    // Tauri fills the two {} with the global thresholds.
                    let high = format!("{:.0}", high_default);
                    let critical = format!("{:.0}", critical_default);
                    let text =
                        format_locale(self.lang(), K::QuotaWarningInherited, &[&high, &critical]);
                    fields.push(
                        div()
                            .py(px(6.0))
                            .text_size(px(12.0))
                            .text_color(rgb(crate::theme::current().text_2))
                            .child(text)
                            .into_any_element(),
                    );
                }
                "custom" => {
                    let cli = id.cli_name();
                    let high = w.high.unwrap_or(high_default);
                    let critical = w.critical.unwrap_or(critical_default);
                    for (part, label, value) in [
                        ("high", K::QuotaWarningWarning, high),
                        ("critical", K::QuotaWarningCritical, critical),
                    ] {
                        let key = format!("quota:{cli}:{name}:{part}");
                        let window = name;
                        let input = self.prov_field(
                            &key,
                            SharedString::default(),
                            false,
                            move || format!("{:.0}", value),
                            move |this, text, cx| set_threshold(this, id, window, part, &text, cx),
                            cx,
                        );
                        let view = cx.entity().downgrade();
                        input.update(cx, |i, _| {
                            i.set_on_change(live_save(
                                view,
                                id,
                                window.to_string(),
                                part.to_string(),
                            ))
                        });
                        self.prov_field_on_blur(
                            &key,
                            move |this, text, cx| set_threshold(this, id, window, part, &text, cx),
                            cx,
                        );
                        let lang = self.lang();
                        // Step button: moves the box by dir points, saves, and updates the box text.
                        let stepper = |dir: f64, glyph: &'static str, cx: &mut Context<Self>| {
                            let key = key.clone();
                            div()
                                .id(SharedString::from(format!(
                                    "quota-step-{cli}-{name}-{part}-{glyph}"
                                )))
                                .role(Role::Button)
                                .aria_label(SharedString::from(format!(
                                    "{} {glyph}1%",
                                    get_text(lang, label)
                                )))
                                .w(px(22.0))
                                .h(px(22.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(white(0.1))
                                .bg(white(0.04))
                                .cursor_pointer()
                                .child(glyph)
                                .on_press(cx.listener(move |this, _, _, cx| {
                                    let cur = this
                                        .prov_field_text(&key, cx)
                                        .trim()
                                        .trim_end_matches('%')
                                        .trim()
                                        .parse::<f64>()
                                        .unwrap_or(value);
                                    let shown =
                                        format!("{:.0}", (cur + dir).clamp(0.0, 100.0).round());
                                    set_threshold(this, id, window, part, &shown, cx);
                                    if let Some(e) =
                                        this.providers.inputs.borrow().get(&key).cloned()
                                    {
                                        e.update(cx, |i, cx| i.set_text(shown.clone(), cx));
                                    }
                                }))
                        };
                        let control = div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(stepper(-1.0, "−", cx))
                            .child(div().w(px(64.0)).child(input))
                            .child(stepper(1.0, "+", cx))
                            .child(
                                div()
                                    .text_color(rgb(crate::theme::current().text_2))
                                    .child("%"),
                            )
                            .into_any_element();
                        fields.push(Self::field(self.t(label), None, control));
                    }
                }
                _ => {}
            }
        }

        Self::group(Some(self.t(K::QuotaWarningsTitle)), fields, Some(footer))
            .when(!live, |d| d.opacity(0.62))
    }
}

#[cfg(test)]
mod tests {
    use super::parse_threshold;

    #[test]
    fn threshold_text_is_clamped_rounded_and_rejects_non_numbers() {
        assert_eq!(parse_threshold("150"), Some(100.0));
        assert_eq!(parse_threshold(" 42.6% "), Some(43.0));
        assert_eq!(parse_threshold("-5"), Some(0.0));
        assert_eq!(parse_threshold("80"), Some(80.0));
        assert_eq!(parse_threshold(""), None);
        assert_eq!(parse_threshold("-"), None);
        assert_eq!(parse_threshold("abc"), None);
        assert_eq!(parse_threshold("NaN"), None);
        assert_eq!(parse_threshold("inf"), None);
    }
}
