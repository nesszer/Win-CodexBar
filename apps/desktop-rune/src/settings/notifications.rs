//! Notifications pane: alert toggles, usage thresholds and sound settings, ported from
//! apps/desktop-gpui/src/settings_window/notifications_pane.rs and the Tauri GeneralTab.

use std::time::Duration;

use codexbar::locale::LocaleKey as K;
use codexbar::settings::{NotificationSoundPaths, NotificationSoundTheme, Settings};
use codexbar::sound::{NotificationSoundEvent, play_alert};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::settings::{SettingsWin, ui};

const SOUND_EVENTS: [NotificationSoundEvent; 7] = [
    NotificationSoundEvent::PredictiveWarning,
    NotificationSoundEvent::HighUsage,
    NotificationSoundEvent::CriticalUsage,
    NotificationSoundEvent::Exhausted,
    NotificationSoundEvent::StatusIssue,
    NotificationSoundEvent::SessionDepleted,
    NotificationSoundEvent::SessionRestored,
];

const PACE_LEAD_PRESETS: [u16; 5] = [0, 6, 12, 24, 48];

/// How long the test sound keeps the button busy.
const PREVIEW_MS: u64 = 1500;

/// This pane's own UI state (open popups, text being edited, scroll). Only this piece edits it.
#[derive(Default)]
pub struct State {
    pub playing: Option<NotificationSoundEvent>,
    pub sound_error: Option<String>,
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.settings;
    let muted = !settings.show_notifications;
    let pace_on = settings.predictive_pace_warning_enabled;
    let saved_lead = settings.predictive_pace_warning_lead_hours;
    let lead_enabled = !muted && pace_on;

    let lead_control = if lead_enabled {
        let options: Vec<(String, String)> = pace_lead_options(saved_lead)
            .into_iter()
            .map(|hours| (hours.to_string(), lead_label(s, hours)))
            .collect();
        labelled_select(
            k,
            layer,
            "pace-lead",
            &s.t(K::PredictivePaceWarningLeadLabel),
            &options,
            &saved_lead.to_string(),
            choose_pace_lead,
        )
    } else {
        value_box("pace-lead-value", &lead_label(s, saved_lead), 140.0, false)
    };

    let alerts = vec![
        toggle_row(
            s,
            "credential",
            K::CredentialExpiryNotifications,
            K::CredentialExpiryNotificationsHelper,
            settings.credential_expiry_notifications_enabled,
            !muted,
            |s: &mut SettingsWin, on: bool| {
                s.update(move |c| c.credential_expiry_notifications_enabled = on)
            },
        ),
        toggle_row(
            s,
            "session-quota",
            K::SessionQuotaNotifications,
            K::SessionQuotaNotificationsHelper,
            settings.session_quota_notifications_enabled,
            true,
            |s: &mut SettingsWin, on: bool| {
                s.update(move |c| c.session_quota_notifications_enabled = on)
            },
        ),
        toggle_row(
            s,
            "show-notifications",
            K::ShowNotifications,
            K::ShowNotificationsHelper,
            settings.show_notifications,
            true,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.show_notifications = on),
        ),
        toggle_row(
            s,
            "pace-warnings",
            K::PredictivePaceWarnings,
            K::PredictivePaceWarningsHelper,
            pace_on,
            !muted,
            |s: &mut SettingsWin, on: bool| {
                s.update(move |c| c.predictive_pace_warning_enabled = on)
            },
        ),
        ui::field(
            "pace-lead",
            &s.t(K::PredictivePaceWarningLeadLabel),
            Some(&s.t(K::PredictivePaceWarningLeadHelper)),
            lead_control,
        ),
        toggle_row(
            s,
            "limit-reset",
            K::LimitResetNotifications,
            K::LimitResetNotificationsHelper,
            settings.limit_reset_notifications_enabled,
            true,
            |s: &mut SettingsWin, on: bool| {
                s.update(move |c| c.limit_reset_notifications_enabled = on)
            },
        ),
        toggle_row(
            s,
            "codex-reset-credit",
            K::CodexResetCreditExpiryNotifications,
            K::CodexResetCreditExpiryNotificationsHelper,
            settings.codex_reset_credit_expiry_notifications_enabled,
            true,
            |s: &mut SettingsWin, on: bool| {
                s.update(move |c| c.codex_reset_credit_expiry_notifications_enabled = on)
            },
        ),
        toggle_row(
            s,
            "upcoming-reset",
            K::UpcomingResetNotifications,
            K::UpcomingResetNotificationsHelper,
            settings.upcoming_reset_notifications_enabled,
            !muted,
            |s: &mut SettingsWin, on: bool| {
                s.update(move |c| c.upcoming_reset_notifications_enabled = on)
            },
        ),
    ];
    let alerts_group = ui::group(
        "notifications-alerts",
        Some(&s.t(K::SectionAlerts)),
        alerts,
        None,
    );

    let thresholds = vec![
        ui::field(
            "threshold-high",
            &s.t(K::WarningAtPercentUsed),
            Some(&s.t(K::HighUsageThresholdHelper)),
            threshold_stepper("high-threshold", settings.high_usage_threshold, true),
        ),
        ui::field(
            "threshold-critical",
            &s.t(K::CriticalAtPercentUsed),
            Some(&s.t(K::CriticalUsageThresholdHelper)),
            threshold_stepper(
                "critical-threshold",
                settings.critical_usage_threshold,
                false,
            ),
        ),
    ];
    let thresholds_group = ui::group(
        "notifications-thresholds",
        None,
        thresholds,
        Some(ui::note(&s.t(K::ThresholdsCaption))),
    );

    let mut sound = vec![toggle_row(
        s,
        "sound",
        K::SoundEnabled,
        K::SoundEnabledHelper,
        settings.sound_enabled,
        true,
        |s: &mut SettingsWin, on: bool| s.update(move |c| c.sound_enabled = on),
    )];
    if settings.sound_enabled {
        let current = match settings.notification_sound_theme {
            NotificationSoundTheme::Windows => "windows",
            NotificationSoundTheme::CodexBar => "codexBar",
        };
        let theme_options = vec![
            ("windows".to_owned(), s.t(K::NotificationSoundThemeWindows)),
            (
                "codexBar".to_owned(),
                s.t(K::NotificationSoundThemeCodexBar),
            ),
        ];
        sound.push(ui::field(
            "sound-theme",
            &s.t(K::NotificationSoundTheme),
            Some(&s.t(K::NotificationSoundThemeHelper)),
            labelled_select(
                k,
                layer,
                "sound-theme-select",
                &s.t(K::NotificationSoundTheme),
                &theme_options,
                current,
                choose_theme,
            ),
        ));
        for event in SOUND_EVENTS {
            sound.push(sound_row(s, event));
        }
    }
    let sound_footer = s.panes.notifications.sound_error.as_ref().map(|e| {
        text(e.as_str())
            .font(TextStyle::new(12.0, 400.0))
            .color(ui::pal().error)
            .wrap()
    });
    let sound_group = ui::group("notifications-sound", None, sound, sound_footer);

    col()
        .key("notifications")
        .gap(16.0)
        .child(alerts_group)
        .child(thresholds_group)
        .child(sound_group)
}

/// Maps an event to its label and helper keys (GPUI `sound_keys`).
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

fn event_slug(event: NotificationSoundEvent) -> &'static str {
    match event {
        NotificationSoundEvent::PredictiveWarning => "predictive",
        NotificationSoundEvent::HighUsage => "high-usage",
        NotificationSoundEvent::CriticalUsage => "critical-usage",
        NotificationSoundEvent::Exhausted => "exhausted",
        NotificationSoundEvent::StatusIssue => "status-issue",
        NotificationSoundEvent::SessionDepleted => "session-depleted",
        NotificationSoundEvent::SessionRestored => "session-restored",
    }
}

fn path_slot(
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

fn sound_path(paths: &NotificationSoundPaths, event: NotificationSoundEvent) -> Option<&String> {
    match event {
        NotificationSoundEvent::PredictiveWarning => paths.predictive_warning.as_ref(),
        NotificationSoundEvent::HighUsage => paths.high_usage.as_ref(),
        NotificationSoundEvent::CriticalUsage => paths.critical_usage.as_ref(),
        NotificationSoundEvent::Exhausted => paths.exhausted.as_ref(),
        NotificationSoundEvent::StatusIssue => paths.status_issue.as_ref(),
        NotificationSoundEvent::SessionDepleted => paths.session_depleted.as_ref(),
        NotificationSoundEvent::SessionRestored => paths.session_restored.as_ref(),
    }
}

/// The last path segment, splitting on both `/` and `\\` so Windows paths work on any host.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The presets, plus the saved value when it isn't one of them (sorted in).
fn pace_lead_options(saved: u16) -> Vec<u16> {
    let mut options = PACE_LEAD_PRESETS.to_vec();
    if !options.contains(&saved) {
        options.push(saved);
        options.sort_unstable();
    }
    options
}

fn lead_label(s: &SettingsWin, hours: u16) -> String {
    if hours == 0 {
        s.t(K::PredictivePaceWarningLeadAny)
    } else {
        let value = hours.to_string();
        s.tf(K::PredictivePaceWarningLeadHours, &[value.as_str()])
    }
}

/// A pill button. Disabled buttons are drawn dimmed with no press handler.
fn action(
    key: &str,
    label: &str,
    enabled: bool,
    on: impl Fn(&mut SettingsWin) + Send + Sync + 'static,
) -> El {
    let p = ui::pal();
    let text_color = if enabled { p.text } else { p.text.alpha(0.4) };
    let mut button = el()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .px(12.0)
        .py(5.0)
        .radius(6.0)
        .fill(if enabled {
            ui::tint(0.08)
        } else {
            ui::tint(0.04)
        });
    if enabled {
        button = button
            .focusable(true)
            .hover(ui::tint(0.14))
            .on_press(move |s: &mut SettingsWin| on(s));
    }
    button.child(
        text(label)
            .key("label")
            .font(TextStyle::new(12.5, 600.0))
            .color(text_color)
            .a11y_hidden(),
    )
}

/// `ui::select` with an accessible name: `label` is the field label this select stands for.
fn labelled_select(
    k: &Kit,
    layer: &mut Vec<El>,
    key: &str,
    label: &str,
    options: &[(String, String)],
    current: &str,
    choose: fn(&mut SettingsWin, &str),
) -> El {
    let opts: Vec<rune_kit::SelectOption> = options
        .iter()
        .map(|(id, shown)| rune_kit::SelectOption::new(id.clone(), shown.clone()))
        .collect();
    rune_kit::Select::options(key.to_owned(), opts)
        .label(label)
        .current(Some(current))
        .on_choose(move |s: &mut SettingsWin, id: &str, _tx: &mut Tx| choose(s, id))
        .build(k, layer)
}

/// The Tauri switch; drawn dimmed and inert when `enabled` is false.
fn switch(key: &str, label: &str, on: bool, enabled: bool, flip: fn(&mut SettingsWin, bool)) -> El {
    if enabled {
        return ui::toggle(key, on, flip).label(label);
    }
    let p = ui::pal();
    let (track, knob) = if on {
        (p.accent.alpha(0.4), Color::srgb(0xffffff).alpha(0.4))
    } else {
        (ui::tint(0.08), p.control.alpha(0.4))
    };
    el().key(key.to_owned())
        .role("switch")
        .label(label)
        .checked(on)
        .size(32.0, 18.0)
        .radius(9.0)
        .fill(track)
        .child(
            el().key("knob")
                .size(14.0, 14.0)
                .absolute(if on { 16.0 } else { 2.0 }, 2.0)
                .radius(7.0)
                .fill(knob),
        )
}

fn toggle_row(
    s: &SettingsWin,
    key: &str,
    label: K,
    helper: K,
    on: bool,
    enabled: bool,
    flip: fn(&mut SettingsWin, bool),
) -> El {
    ui::field(
        key,
        &s.t(label),
        Some(&s.t(helper)),
        switch(&format!("{key}-switch"), &s.t(label), on, enabled, flip),
    )
}

/// A fixed-width read-only box (used for steppers' values and disabled pickers).
fn value_box(key: &str, value: &str, width: f32, enabled: bool) -> El {
    let p = ui::pal();
    el().key(key.to_owned())
        .size(width, 27.0)
        .radius(6.0)
        .fill(ui::tint(0.05))
        .border(1.0, ui::tint(0.08))
        .center()
        .child(
            text(value)
                .font(TextStyle::new(12.5, 400.0))
                .color(if enabled { p.text } else { p.text.alpha(0.4) }),
        )
}

fn threshold_stepper(key: &str, value: f64, high: bool) -> El {
    let shown = format!("{value:.0}");
    row()
        .key(key.to_owned())
        .gap(6.0)
        .center_y()
        .child(action(
            &format!("{key}-down"),
            "-",
            true,
            move |s: &mut SettingsWin| step_threshold(s, high, -5.0),
        ))
        .child(value_box(&format!("{key}-value"), &shown, 56.0, true))
        .child(action(
            &format!("{key}-up"),
            "+",
            true,
            move |s: &mut SettingsWin| step_threshold(s, high, 5.0),
        ))
}

fn step_threshold(s: &mut SettingsWin, high: bool, delta: f64) {
    s.update(move |c: &mut Settings| {
        let slot = if high {
            &mut c.high_usage_threshold
        } else {
            &mut c.critical_usage_threshold
        };
        *slot = (*slot + delta).clamp(0.0, 100.0);
    });
}

fn choose_pace_lead(s: &mut SettingsWin, id: &str) {
    let Ok(hours) = id.parse::<u16>() else {
        return;
    };
    s.update(move |c: &mut Settings| c.predictive_pace_warning_lead_hours = hours);
}

fn choose_theme(s: &mut SettingsWin, id: &str) {
    let theme = match id {
        "windows" => NotificationSoundTheme::Windows,
        "codexBar" => NotificationSoundTheme::CodexBar,
        _ => return,
    };
    s.update(move |c: &mut Settings| c.notification_sound_theme = theme);
}

fn sound_row(s: &SettingsWin, event: NotificationSoundEvent) -> El {
    let (label, helper) = sound_keys(event);
    let slug = event_slug(event);
    let state = &s.panes.notifications;
    let busy = state.playing.is_some();
    let playing_this = state.playing == Some(event);
    let file_label = match sound_path(&s.settings.notification_sound_paths, event) {
        Some(path) => file_name(path).to_owned(),
        None => s.t(K::NotificationSoundChooseFile),
    };
    let test_label = if playing_this {
        s.t(K::NotificationTestSoundPlaying)
    } else {
        s.t(K::NotificationTestSound)
    };

    let mut controls = row()
        .key(format!("sound-{slug}-controls"))
        .gap(8.0)
        .center_y()
        .child(action(
            &format!("sound-{slug}-file"),
            &file_label,
            true,
            move |_: &mut SettingsWin| choose_sound_file(event),
        ))
        .child(action(
            &format!("sound-{slug}-test"),
            &test_label,
            !busy,
            move |s: &mut SettingsWin| test_sound(s, event),
        ));
    if sound_path(&s.settings.notification_sound_paths, event).is_some() {
        controls = controls.child(action(
            &format!("sound-{slug}-clear"),
            &s.t(K::NotificationSoundClearFile),
            true,
            move |s: &mut SettingsWin| clear_sound_file(s, event),
        ));
    }
    ui::field(
        &format!("sound-{slug}"),
        &s.t(label),
        Some(&s.t(helper)),
        controls,
    )
}

fn clear_sound_file(s: &mut SettingsWin, event: NotificationSoundEvent) {
    s.update(move |c: &mut Settings| *path_slot(&mut c.notification_sound_paths, event) = None);
}

/// Opens the file picker off the UI thread, then stores the chosen .wav on the window.
fn choose_sound_file(event: NotificationSoundEvent) {
    let Some(h) = super::handle() else {
        return;
    };
    std::thread::spawn(move || {
        let Some(picked) = pick_wav_file() else {
            return;
        };
        if !picked.to_ascii_lowercase().ends_with(".wav") {
            eprintln!("notifications: sound file must be a .wav file");
            return;
        }
        h.update(move |s: &mut SettingsWin, _tx| {
            s.update(move |c: &mut Settings| {
                *path_slot(&mut c.notification_sound_paths, event) = Some(picked)
            });
        });
    });
}

/// Windows file dialog through PowerShell (WinForms), so no new crate is needed.
#[cfg(windows)]
fn pick_wav_file() -> Option<String> {
    use std::os::windows::process::CommandExt;

    const SCRIPT: &str = "Add-Type -AssemblyName System.Windows.Forms; \
        $d = New-Object System.Windows.Forms.OpenFileDialog; \
        $d.Filter = 'WAV audio (*.wav)|*.wav'; \
        if ($d.ShowDialog() -eq 'OK') { Write-Output $d.FileName }";
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", SCRIPT])
        .creation_flags(0x0800_0000)
        .output()
        .ok()?;
    let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!path.is_empty()).then_some(path)
}

/// The file dialog only exists on Windows; elsewhere the button does nothing.
#[cfg(not(windows))]
fn pick_wav_file() -> Option<String> {
    None
}

/// Plays the event's sound with the current settings and keeps the button busy for a moment.
fn test_sound(s: &mut SettingsWin, event: NotificationSoundEvent) {
    if s.panes.notifications.playing.is_some() {
        return;
    }
    s.panes.notifications.playing = Some(event);
    s.panes.notifications.sound_error = None;
    let settings = s.settings.clone();
    let Some(h) = super::handle() else {
        return;
    };
    std::thread::spawn(move || {
        let result = play_alert(event, &settings).map_err(|e| e.to_string());
        std::thread::sleep(Duration::from_millis(PREVIEW_MS));
        h.update(move |s: &mut SettingsWin, _tx| {
            s.panes.notifications.playing = None;
            s.panes.notifications.sound_error = result.err();
        });
    });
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
