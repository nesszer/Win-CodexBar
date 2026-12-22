//! Notifications pane: port of `NotificationsPane` in
//! apps/desktop-tauri/src/surfaces/settings/tabs/GeneralTab.tsx.

use super::*;
use codexbar::settings::{NotificationSoundPaths, NotificationSoundTheme};
use codexbar::sound::NotificationSoundEvent;
use std::time::Duration;

/// Sound events, in the order the Tauri pane lists them.
const SOUND_EVENTS: [NotificationSoundEvent; 7] = [
    NotificationSoundEvent::PredictiveWarning,
    NotificationSoundEvent::HighUsage,
    NotificationSoundEvent::CriticalUsage,
    NotificationSoundEvent::Exhausted,
    NotificationSoundEvent::StatusIssue,
    NotificationSoundEvent::SessionDepleted,
    NotificationSoundEvent::SessionRestored,
];

/// Element ids (file, test, clear) per entry of `SOUND_EVENTS`.
const SOUND_IDS: [(&str, &str, &str); 7] = [
    ("sound-file-0", "sound-test-0", "sound-clear-0"),
    ("sound-file-1", "sound-test-1", "sound-clear-1"),
    ("sound-file-2", "sound-test-2", "sound-clear-2"),
    ("sound-file-3", "sound-test-3", "sound-clear-3"),
    ("sound-file-4", "sound-test-4", "sound-clear-4"),
    ("sound-file-5", "sound-test-5", "sound-clear-5"),
    ("sound-file-6", "sound-test-6", "sound-clear-6"),
];

/// Pace lead presets from the Tauri pane (hours; 0 means "any").
const PACE_LEAD_PRESETS: [u16; 5] = [0, 6, 12, 24, 48];

/// How long a sound preview shows as playing (Tauri uses 1500 ms).
const PREVIEW_MS: u64 = 1500;

/// Per-window state for this pane.
pub(crate) struct NotificationsState {
    /// Event whose preview is running. Other test buttons are disabled meanwhile.
    playing: Option<NotificationSoundEvent>,
    /// Error from the last preview, shown under the sound group.
    sound_error: Option<String>,
}

impl NotificationsState {
    pub(crate) fn new(_cx: &mut Context<SettingsView>) -> Self {
        Self {
            playing: None,
            sound_error: None,
        }
    }
}

/// Saved pace lead plus the presets, sorted; the saved value is added if it is not a preset.
fn pace_lead_options(saved: u16) -> Vec<u16> {
    let mut options = PACE_LEAD_PRESETS.to_vec();
    if !options.contains(&saved) {
        options.push(saved);
        options.sort_unstable();
    }
    options
}

/// Last path segment, splitting on both `/` and `\\`.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn sound_path(paths: &NotificationSoundPaths, event: NotificationSoundEvent) -> &Option<String> {
    match event {
        NotificationSoundEvent::PredictiveWarning => &paths.predictive_warning,
        NotificationSoundEvent::HighUsage => &paths.high_usage,
        NotificationSoundEvent::CriticalUsage => &paths.critical_usage,
        NotificationSoundEvent::Exhausted => &paths.exhausted,
        NotificationSoundEvent::StatusIssue => &paths.status_issue,
        NotificationSoundEvent::SessionDepleted => &paths.session_depleted,
        NotificationSoundEvent::SessionRestored => &paths.session_restored,
    }
}

fn sound_path_mut(
    paths: &mut NotificationSoundPaths,
    event: NotificationSoundEvent,
) -> &mut Option<String> {
    match event {
        NotificationSoundEvent::PredictiveWarning => &mut paths.predictive_warning,
        NotificationSoundEvent::HighUsage => &mut paths.high_usage,
        NotificationSoundEvent::CriticalUsage => &mut paths.critical_usage,
        NotificationSoundEvent::Exhausted => &mut paths.exhausted,
        NotificationSoundEvent::StatusIssue => &mut paths.status_issue,
        NotificationSoundEvent::SessionDepleted => &mut paths.session_depleted,
        NotificationSoundEvent::SessionRestored => &mut paths.session_restored,
    }
}

/// Label and helper locale keys for a sound event row.
fn sound_keys(event: NotificationSoundEvent) -> (K, K) {
    match event {
        NotificationSoundEvent::PredictiveWarning => (
            K::NotificationSoundEventPredictiveWarning,
            K::NotificationSoundEventPredictiveWarningHelper,
        ),
        NotificationSoundEvent::HighUsage => (
            K::NotificationSoundEventHighUsage,
            K::NotificationSoundEventHighUsageHelper,
        ),
        NotificationSoundEvent::CriticalUsage => (
            K::NotificationSoundEventCriticalUsage,
            K::NotificationSoundEventCriticalUsageHelper,
        ),
        NotificationSoundEvent::Exhausted => (
            K::NotificationSoundEventExhausted,
            K::NotificationSoundEventExhaustedHelper,
        ),
        NotificationSoundEvent::StatusIssue => (
            K::NotificationSoundEventStatusIssue,
            K::NotificationSoundEventStatusIssueHelper,
        ),
        NotificationSoundEvent::SessionDepleted => (
            K::NotificationSoundEventSessionDepleted,
            K::NotificationSoundEventSessionDepletedHelper,
        ),
        NotificationSoundEvent::SessionRestored => (
            K::NotificationSoundEventSessionRestored,
            K::NotificationSoundEventSessionRestoredHelper,
        ),
    }
}

/// Dims a control and blocks clicks on it when `disabled`.
fn disabled_if(control: AnyElement, disabled: bool) -> AnyElement {
    if !disabled {
        return control;
    }
    div()
        .relative()
        .flex_none()
        .opacity(0.45)
        .child(control)
        .child(div().absolute().top_0().left_0().size_full().occlude())
        .into_any_element()
}

impl SettingsView {
    /// Runs on every render before layout. No data load is needed for this pane.
    pub(crate) fn notifications_ensure(&mut self, _cx: &mut Context<Self>) {}

    /// Plays one sound preview on the background executor, then clears the
    /// "playing" state after `PREVIEW_MS` and records any error.
    pub(crate) fn notifications_test_sound(
        &mut self,
        event: NotificationSoundEvent,
        cx: &mut Context<Self>,
    ) {
        if self.notifications.playing.is_some() {
            return;
        }
        self.notifications.playing = Some(event);
        self.notifications.sound_error = None;
        let settings = self.settings.clone();
        let play = cx.background_executor().spawn(async move {
            codexbar::sound::play_alert(event, &settings).map_err(|e| e.to_string())
        });
        let delay = cx
            .background_executor()
            .timer(Duration::from_millis(PREVIEW_MS));
        cx.spawn(async move |this, cx| {
            let result = play.await;
            delay.await;
            this.update(cx, |this, cx| {
                this.notifications.playing = None;
                this.notifications.sound_error = result.err();
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Number control: − / value / + in steps of 5, clamped to 0..=100.
    fn notifications_stepper(
        &self,
        dec_id: &'static str,
        inc_id: &'static str,
        value: f64,
        set: fn(&mut Settings, f64),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let down = (value - 5.0).clamp(0.0, 100.0);
        let up = (value + 5.0).clamp(0.0, 100.0);
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_none()
            .child(
                Self::button(dec_id, "−".into(), false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.update(cx, |s| set(s, down));
                    },
                )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(56.0))
                    .h(px(27.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(white(0.1))
                    .text_size(px(12.48))
                    .text_color(rgb(crate::theme::current().text))
                    .child(format!("{}", value)),
            )
            .child(
                Self::button(inc_id, "+".into(), false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.update(cx, |s| set(s, up));
                    },
                )),
            )
            .into_any_element()
    }

    /// One sound event row: file button (placeholder), test button, clear button when a path is set.
    fn notifications_sound_row(
        &self,
        index: usize,
        event: NotificationSoundEvent,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.lang();
        let t = |k| -> SharedString { get_text(lang, k).into() };
        let (label, helper) = sound_keys(event);
        let (file_id, test_id, clear_id) = SOUND_IDS[index];
        let path = sound_path(&self.settings.notification_sound_paths, event).clone();
        let file_label: SharedString = match &path {
            Some(p) => SharedString::from(file_name(p).to_string()),
            None => t(K::NotificationSoundChooseFile),
        };
        let busy = self.notifications.playing.is_some();
        let playing_this = self.notifications.playing == Some(event);
        let test_label = if playing_this {
            t(K::NotificationTestSoundPlaying)
        } else {
            t(K::NotificationTestSound)
        };

        // Tauri opens a .wav-filtered file dialog. GPUI's native dialog has no filter, so a
        // picked file that is not .wav is refused here.
        let file_btn = Self::button(file_id, file_label, false)
            .on_click(cx.listener(move |_this, _, _, cx| {
                let rx = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: None,
                });
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(paths))) = rx.await else {
                        return;
                    };
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    let is_wav = path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("wav"));
                    if !is_wav {
                        eprintln!("notifications: sound file must be a .wav file");
                        return;
                    }
                    let picked = path.to_string_lossy().to_string();
                    this.update(cx, |this, cx| {
                        this.update(cx, |s| {
                            *sound_path_mut(&mut s.notification_sound_paths, event) = Some(picked);
                        });
                    })
                    .ok();
                })
                .detach();
            }))
            .into_any_element();
        let test_btn = disabled_if(
            Self::button(test_id, test_label, false)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.notifications_test_sound(event, cx);
                }))
                .into_any_element(),
            busy,
        );
        let mut controls = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .flex_none()
            .child(file_btn)
            .child(test_btn);
        if path.is_some() {
            controls = controls.child(
                Self::button(clear_id, t(K::NotificationSoundClearFile), false)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.update(cx, |s| {
                            *sound_path_mut(&mut s.notification_sound_paths, event) = None;
                        });
                    }))
                    .into_any_element(),
            );
        }
        Self::field(t(label), Some(t(helper)), controls.into_any_element())
    }

    pub(crate) fn notifications_pane(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.settings;
        let lang = self.lang();
        let t = |k| -> SharedString { get_text(lang, k).into() };

        let alerts_muted = !s.show_notifications;
        let pace_on = s.predictive_pace_warning_enabled;
        let saved_lead = s.predictive_pace_warning_lead_hours;
        let lead_options: Vec<(String, SharedString)> = pace_lead_options(saved_lead)
            .into_iter()
            .map(|h| {
                let label = if h == 0 {
                    t(K::PredictivePaceWarningLeadAny)
                } else {
                    SharedString::from(format_locale(
                        lang,
                        K::PredictivePaceWarningLeadHours,
                        &[&h.to_string()],
                    ))
                };
                (h.to_string(), label)
            })
            .collect();
        let lead_value = saved_lead.to_string();

        // Alerts
        let alerts = Self::group(
            Some(t(K::SectionAlerts)),
            vec![
                Self::field(
                    t(K::CredentialExpiryNotifications),
                    Some(t(K::CredentialExpiryNotificationsHelper)),
                    disabled_if(
                        self.toggle(
                            "credential-expiry",
                            t(K::CredentialExpiryNotifications),
                            s.credential_expiry_notifications_enabled,
                            |this, on, cx| {
                                this.update(cx, |s| s.credential_expiry_notifications_enabled = on);
                            },
                            cx,
                        ),
                        alerts_muted,
                    ),
                ),
                Self::field(
                    t(K::SessionQuotaNotifications),
                    Some(t(K::SessionQuotaNotificationsHelper)),
                    self.toggle(
                        "session-quota",
                        t(K::SessionQuotaNotifications),
                        s.session_quota_notifications_enabled,
                        |this, on, cx| {
                            this.update(cx, |s| s.session_quota_notifications_enabled = on);
                        },
                        cx,
                    ),
                ),
                Self::field(
                    t(K::ShowNotifications),
                    Some(t(K::ShowNotificationsHelper)),
                    self.toggle(
                        "show-notifications",
                        t(K::ShowNotifications),
                        s.show_notifications,
                        |this, on, cx| {
                            this.update(cx, |s| s.show_notifications = on);
                        },
                        cx,
                    ),
                ),
                Self::field(
                    t(K::PredictivePaceWarnings),
                    Some(t(K::PredictivePaceWarningsHelper)),
                    disabled_if(
                        self.toggle(
                            "pace-warning",
                            t(K::PredictivePaceWarnings),
                            pace_on,
                            |this, on, cx| {
                                this.update(cx, |s| s.predictive_pace_warning_enabled = on);
                            },
                            cx,
                        ),
                        alerts_muted,
                    ),
                ),
                Self::field(
                    t(K::PredictivePaceWarningLeadLabel),
                    Some(t(K::PredictivePaceWarningLeadHelper)),
                    disabled_if(
                        self.select(
                            "pace-lead",
                            lead_options,
                            &lead_value,
                            |this, v, cx| {
                                if let Ok(h) = v.parse::<u16>() {
                                    this.update(cx, |s| s.predictive_pace_warning_lead_hours = h);
                                }
                            },
                            cx,
                        ),
                        alerts_muted || !pace_on,
                    ),
                ),
                Self::field(
                    t(K::LimitResetNotifications),
                    Some(t(K::LimitResetNotificationsHelper)),
                    self.toggle(
                        "limit-reset",
                        t(K::LimitResetNotifications),
                        s.limit_reset_notifications_enabled,
                        |this, on, cx| {
                            this.update(cx, |s| s.limit_reset_notifications_enabled = on);
                        },
                        cx,
                    ),
                ),
                Self::field(
                    t(K::CodexResetCreditExpiryNotifications),
                    Some(t(K::CodexResetCreditExpiryNotificationsHelper)),
                    self.toggle(
                        "codex-credit-expiry",
                        t(K::CodexResetCreditExpiryNotifications),
                        s.codex_reset_credit_expiry_notifications_enabled,
                        |this, on, cx| {
                            this.update(cx, |s| {
                                s.codex_reset_credit_expiry_notifications_enabled = on
                            });
                        },
                        cx,
                    ),
                ),
                Self::field(
                    t(K::UpcomingResetNotifications),
                    Some(t(K::UpcomingResetNotificationsHelper)),
                    disabled_if(
                        self.toggle(
                            "upcoming-reset",
                            t(K::UpcomingResetNotifications),
                            s.upcoming_reset_notifications_enabled,
                            |this, on, cx| {
                                this.update(cx, |s| s.upcoming_reset_notifications_enabled = on);
                            },
                            cx,
                        ),
                        alerts_muted,
                    ),
                ),
            ],
            None,
        )
        .flex_none();

        // Thresholds
        let thresholds = Self::group(
            None,
            vec![
                Self::field(
                    t(K::WarningAtPercentUsed),
                    Some(t(K::HighUsageThresholdHelper)),
                    self.notifications_stepper(
                        "high-dec",
                        "high-inc",
                        s.high_usage_threshold,
                        |s: &mut Settings, v: f64| s.high_usage_threshold = v,
                        cx,
                    ),
                ),
                Self::field(
                    t(K::CriticalAtPercentUsed),
                    Some(t(K::CriticalUsageThresholdHelper)),
                    self.notifications_stepper(
                        "critical-dec",
                        "critical-inc",
                        s.critical_usage_threshold,
                        |s: &mut Settings, v: f64| s.critical_usage_threshold = v,
                        cx,
                    ),
                ),
            ],
            Some(div().child(t(K::ThresholdsCaption)).into_any_element()),
        )
        .flex_none();

        // Sound
        let sound_on = s.sound_enabled;
        let mut sound_fields = vec![Self::field(
            t(K::SoundEnabled),
            Some(t(K::SoundEnabledHelper)),
            self.toggle(
                "sound-enabled",
                t(K::SoundEnabled),
                sound_on,
                |this, on, cx| {
                    this.update(cx, |s| s.sound_enabled = on);
                },
                cx,
            ),
        )];
        if sound_on {
            let themes = vec![
                ("windows".to_string(), t(K::NotificationSoundThemeWindows)),
                ("codexBar".to_string(), t(K::NotificationSoundThemeCodexBar)),
            ];
            let theme_value = match s.notification_sound_theme {
                NotificationSoundTheme::Windows => "windows",
                NotificationSoundTheme::CodexBar => "codexBar",
            };
            sound_fields.push(Self::field(
                t(K::NotificationSoundTheme),
                Some(t(K::NotificationSoundThemeHelper)),
                self.select(
                    "sound-theme",
                    themes,
                    theme_value,
                    |this, v, cx| {
                        let theme = if v == "codexBar" {
                            NotificationSoundTheme::CodexBar
                        } else {
                            NotificationSoundTheme::Windows
                        };
                        this.update(cx, |s| s.notification_sound_theme = theme);
                    },
                    cx,
                ),
            ));
            for (index, event) in SOUND_EVENTS.into_iter().enumerate() {
                sound_fields.push(self.notifications_sound_row(index, event, cx));
            }
        }
        let sound_footer = self.notifications.sound_error.as_ref().map(|e| {
            div()
                .text_color(rgb(crate::theme::current().error_row))
                .child(e.clone())
                .into_any_element()
        });
        let sound = Self::group(None, sound_fields, sound_footer).flex_none();

        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(alerts)
            .child(thresholds)
            .child(sound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pace_lead_options_adds_and_sorts_saved_value() {
        assert_eq!(pace_lead_options(12), vec![0, 6, 12, 24, 48]);
        assert_eq!(pace_lead_options(8), vec![0, 6, 8, 12, 24, 48]);
        assert_eq!(pace_lead_options(72), vec![0, 6, 12, 24, 48, 72]);
    }

    #[test]
    fn file_name_handles_both_separators() {
        assert_eq!(file_name(r"C:\Sounds\alert.wav"), "alert.wav");
        assert_eq!(file_name("/opt/alert.wav"), "alert.wav");
        assert_eq!(file_name("alert.wav"), "alert.wav");
    }
}
