//! General. Owned by piece C1; see `settings/mod.rs` for the frozen contract.

use std::path::PathBuf;

use codexbar::currency::{CURRENCIES, normalize_preferred_currency};
use codexbar::locale::LocaleKey as K;
use codexbar::settings::{
    Language, LowPowerModePreference, PreferencesDocument, Settings, ThemePreference,
};
use codexbar::switcher_shortcuts::{self, SwitcherShortcutError};
use rune::tok::TextStyle;
use rune::{Cx, El, Key, KeyEvent, Tx, col, row, text};
use rune_kit::{Dialog, Kit};

use crate::settings::{SettingsWin, ui};

const APP_VERSION: &str = "0.87.0";

/// This pane's own UI state (open popups, text being edited, scroll). Only this piece edits it.
#[derive(Default)]
pub struct State {
    /// The shortcut chip currently capturing key presses, if any.
    pub recording: Option<Recording>,
    /// Result line under the portable preferences group.
    pub transfer: Option<Result<String, String>>,
    pub switcher_sheet: bool,
    /// Error line inside the provider switcher sheet.
    pub switcher_error: Option<String>,
}

/// Which shortcut a key capture writes to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Recording {
    Global,
    Switcher(&'static str),
}

impl Recording {
    fn chip_key(self) -> String {
        match self {
            Self::Global => "shortcut-chip".to_owned(),
            Self::Switcher(action) => format!("sw-chip-{action}"),
        }
    }
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    let p = ui::pal();
    let t = |key: K| s.t(key);
    let st = &s.panes.general;
    let settings = &s.settings;

    let mut lang_options = vec![("system".to_owned(), t(K::InterfaceLanguageSystem))];
    lang_options.extend(
        Language::all()
            .iter()
            .map(|l| (l.label().to_owned(), l.display_name().to_owned())),
    );
    let lang_current = if settings.ui_language_follows_system {
        "system".to_owned()
    } else {
        settings.ui_language.label().to_owned()
    };

    let mut currency_options = vec![("AUTO".to_owned(), t(K::PreferredCurrencyAuto))];
    currency_options.extend(
        CURRENCIES
            .iter()
            .map(|c| (c.code.to_owned(), format!("{} ({})", c.code, c.symbol))),
    );
    let currency_current = normalize_preferred_currency(&settings.preferred_currency_code);

    let theme_current = match settings.theme {
        ThemePreference::Auto => "auto",
        ThemePreference::Light => "light",
        ThemePreference::Dark => "dark",
    };
    let theme_options = vec![
        ("auto".to_owned(), t(K::ThemeAutoOption)),
        ("light".to_owned(), t(K::ThemeLightOption)),
        ("dark".to_owned(), t(K::ThemeDarkOption)),
    ];

    let secs = settings.refresh_interval_secs.to_string();
    let refresh_current = if settings.adaptive_refresh {
        "adaptive".to_owned()
    } else {
        secs.clone()
    };
    let mut refresh_options: Vec<(String, String)> = [
        ("0", K::RefreshIntervalManual),
        ("60", K::RefreshInterval1Min),
        ("120", K::RefreshInterval2Min),
        ("300", K::RefreshInterval5Min),
        ("900", K::RefreshInterval15Min),
        ("1800", K::RefreshInterval30Min),
        ("3600", K::RefreshInterval1Hour),
        ("adaptive", K::RefreshIntervalAdaptive),
    ]
    .into_iter()
    .map(|(value, key)| (value.to_owned(), t(key)))
    .collect();
    if !settings.adaptive_refresh && !refresh_options.iter().any(|(v, _)| *v == refresh_current) {
        refresh_options.push((
            refresh_current.clone(),
            format!("{} {}", secs, t(K::UsageSpendSeconds)),
        ));
    }

    let low_power_current = match settings.low_power_mode_preference {
        LowPowerModePreference::Off => "off",
        LowPowerModePreference::On => "on",
        LowPowerModePreference::Automatic => "automatic",
    };
    let low_power_options = vec![
        ("off".to_owned(), t(K::LowPowerModeOff)),
        ("on".to_owned(), t(K::LowPowerModeOn)),
        ("automatic".to_owned(), t(K::LowPowerModeAutomatic)),
    ];

    let startup = ui::group(
        "startup",
        Some(t(K::StartupSettings).as_str()),
        vec![
            ui::field(
                "language",
                &t(K::InterfaceLanguage),
                Some(t(K::GeneralLanguageHelper).as_str()),
                ui::select(
                    k,
                    layer,
                    "language",
                    &lang_options,
                    &lang_current,
                    choose_language,
                ),
            ),
            ui::field(
                "currency",
                &t(K::PreferredCurrencyLabel),
                Some(t(K::PreferredCurrencyHelper).as_str()),
                ui::select(
                    k,
                    layer,
                    "currency",
                    &currency_options,
                    &currency_current,
                    choose_currency,
                ),
            ),
            ui::field(
                "appearance",
                &t(K::Appearance),
                Some(t(K::ThemeHelper).as_str()),
                ui::select(
                    k,
                    layer,
                    "theme",
                    &theme_options,
                    theme_current,
                    choose_theme,
                ),
            ),
            ui::field(
                "start-at-login",
                &t(K::StartAtLogin),
                Some(t(K::StartAtLoginHelper).as_str()),
                ui::toggle(
                    "start-at-login",
                    settings.start_at_login,
                    |s: &mut SettingsWin, on: bool| {
                        s.update(move |c| {
                            if let Err(e) = c.set_start_at_login(on) {
                                eprintln!("start at login: {e:#}");
                            }
                        })
                    },
                ),
            ),
            ui::field(
                "start-minimized",
                &t(K::StartMinimized),
                Some(t(K::StartMinimizedHelper).as_str()),
                ui::toggle(
                    "start-minimized",
                    settings.start_minimized,
                    |s: &mut SettingsWin, on: bool| s.update(move |c| c.start_minimized = on),
                ),
            ),
        ],
        None,
    );

    let refresh_footer = (!settings.adaptive_refresh && settings.refresh_interval_secs == 0)
        .then(|| ui::note(t(K::RefreshManualFooter).as_str()));
    let refreshing = ui::group(
        "refreshing",
        Some(t(K::SectionRefreshing).as_str()),
        vec![
            ui::field(
                "refresh-interval",
                &t(K::RefreshIntervalLabel),
                Some(t(K::RefreshIntervalHelper).as_str()),
                ui::select(
                    k,
                    layer,
                    "refresh-interval",
                    &refresh_options,
                    &refresh_current,
                    choose_refresh,
                ),
            ),
            ui::field(
                "refresh-on-open",
                &t(K::RefreshAllProvidersOnMenuOpen),
                Some(t(K::RefreshAllProvidersOnMenuOpenHelper).as_str()),
                ui::toggle(
                    "refresh-on-open",
                    settings.refresh_all_providers_on_menu_open,
                    |s: &mut SettingsWin, on: bool| {
                        s.update(move |c| c.refresh_all_providers_on_menu_open = on)
                    },
                ),
            ),
            ui::field(
                "low-power",
                &t(K::LowPowerMode),
                Some(t(K::LowPowerModeHelper).as_str()),
                ui::select(
                    k,
                    layer,
                    "low-power",
                    &low_power_options,
                    low_power_current,
                    choose_low_power,
                ),
            ),
            ui::field(
                "status-checks",
                &t(K::CheckProviderStatus),
                Some(t(K::CheckProviderStatusHelper).as_str()),
                ui::toggle(
                    "status-checks",
                    settings.status_checks_enabled,
                    |s: &mut SettingsWin, on: bool| s.update(move |c| c.status_checks_enabled = on),
                ),
            ),
        ],
        refresh_footer,
    );

    let preferences = ui::group(
        "preferences",
        Some(t(K::SectionPreferencesTransfer).as_str()),
        vec![
            ui::field(
                "prefs-files",
                &t(K::PreferencesTransferCaption),
                None,
                row()
                    .key("prefs-buttons")
                    .gap(8.0)
                    .center_y()
                    .child(ui::button(
                        "prefs-export",
                        &t(K::PreferencesExportButton),
                        false,
                        export_prefs,
                    ))
                    .child(ui::button(
                        "prefs-import",
                        &t(K::PreferencesImportButton),
                        false,
                        import_prefs,
                    )),
            ),
            ui::field(
                "switcher-shortcuts",
                &t(K::SwitcherShortcutsTitle),
                Some(t(K::SwitcherShortcutsHelper).as_str()),
                ui::button(
                    "switcher-open",
                    &t(K::SwitcherShortcutsOpenButton),
                    false,
                    |s: &mut SettingsWin, _tx: &mut Tx| {
                        s.panes.general.switcher_sheet = true;
                    },
                ),
            ),
        ],
        Some(ui::note(t(K::PreferencesTransferFooter).as_str())),
    );

    let recording_global = st.recording == Some(Recording::Global);
    let record_label = if recording_global {
        t(K::ShortcutRecordingLabel)
    } else {
        t(K::ShortcutRecordButton)
    };
    let shortcut_control = row()
        .key("shortcut-control")
        .gap(8.0)
        .center_y()
        .child(shortcut_chip(s))
        .child(ui::button(
            "shortcut-record",
            &record_label,
            false,
            |s: &mut SettingsWin, tx: &mut Tx| toggle_recording(s, tx, Recording::Global),
        ))
        .child(ui::button(
            "shortcut-clear",
            &t(K::ShortcutClearButton),
            false,
            |s: &mut SettingsWin, _tx: &mut Tx| commit_global(s, String::new()),
        ));
    let keyboard = ui::group(
        "keyboard",
        Some(t(K::SectionKeyboard).as_str()),
        vec![ui::field(
            "global-shortcut",
            &t(K::GlobalShortcutFieldLabel),
            Some(t(K::GlobalShortcutToggleHelper).as_str()),
            shortcut_control,
        )],
        Some(ui::note(t(K::ShortcutRecordingHint).as_str())),
    );

    let footer = row()
        .key("pane-footer")
        .mt(20.0)
        .center_y()
        .justify_between()
        .child(
            text(format!("{} {APP_VERSION}", t(K::Version)))
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_2),
        )
        .child(ui::button(
            "quit",
            &t(K::QuitCodexBar),
            true,
            |_s: &mut SettingsWin, tx: &mut Tx| tx.quit(),
        ));

    let mut body = col()
        .key("general")
        .gap(20.0)
        .child(startup)
        .child(refreshing)
        .child(preferences);
    if let Some(result) = &st.transfer {
        let (msg, color) = match result {
            Ok(msg) => (msg.as_str(), p.text_2),
            Err(msg) => (msg.as_str(), p.error),
        };
        body = body.child(
            text(msg)
                .key("transfer-result")
                .font(TextStyle::new(12.0, 400.0))
                .color(color)
                .wrap(),
        );
    }
    switcher_sheet(s, k, layer);
    body.child(keyboard).child(footer)
}

/// Opens the provider switcher sheet over the pane (called from `view` so the layer is shared).
pub fn switcher_sheet(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>) {
    let p = ui::pal();
    let t = |key: K| s.t(key);
    let st = &s.panes.general;
    let resolved = switcher_shortcuts::resolve_or_default(&s.settings.switcher_shortcuts);

    let mut rows = col().key("switcher-rows").gap(6.0);
    for (n, &(action, _)) in switcher_shortcuts::DEFAULTS.iter().enumerate() {
        let target = Recording::Switcher(action);
        let recording = st.recording == Some(target);
        let current = resolved
            .get(action)
            .map(String::as_str)
            .unwrap_or(switcher_shortcuts::NONE);
        let chip_label = if recording {
            t(K::SwitcherShortcutRecordingHint)
        } else if current == switcher_shortcuts::NONE {
            t(K::SwitcherShortcutNone)
        } else {
            display_shortcut(current)
        };
        let chip = row()
            .key(target.chip_key())
            .focusable(true)
            .chain_on_key(capture_key)
            .min_w(140.0)
            .h(28.0)
            .px(10.0)
            .center_y()
            .radius(6.0)
            .fill(ui::tint(0.03))
            .border(1.0, if recording { p.accent } else { ui::tint(0.06) })
            .child(
                text(chip_label)
                    .font(TextStyle::new(13.0, 400.0))
                    .color(p.text),
            );
        let record_label = if recording {
            t(K::ShortcutRecordingLabel)
        } else {
            t(K::ShortcutRecordButton)
        };
        let record = row()
            .key(format!("sw-rec-{n}"))
            .role("button")
            .focusable(true)
            .h(28.0)
            .px(10.0)
            .center_y()
            .radius(6.0)
            .fill(ui::tint(0.06))
            .on_press(move |s: &mut SettingsWin, tx: &mut Tx| toggle_recording(s, tx, target))
            .child(
                text(record_label)
                    .font(TextStyle::new(12.0, 400.0))
                    .color(p.text),
            );
        let clear = row()
            .key(format!("sw-clr-{n}"))
            .role("button")
            .focusable(true)
            .h(28.0)
            .px(10.0)
            .center_y()
            .radius(6.0)
            .fill(ui::tint(0.06))
            .on_press(move |s: &mut SettingsWin| {
                assign_switcher(s, action, switcher_shortcuts::NONE)
            })
            .child(
                text(t(K::ShortcutClearButton))
                    .font(TextStyle::new(12.0, 400.0))
                    .color(p.text),
            );
        rows = rows.child(
            row()
                .key(format!("switcher-{n}"))
                .py(4.0)
                .gap(10.0)
                .center_y()
                .child(
                    text(action_label(s, action))
                        .font(TextStyle::new(13.0, 400.0))
                        .color(p.text)
                        .grow(1.0),
                )
                .child(chip)
                .child(record)
                .child(clear),
        );
    }
    if let Some(msg) = &st.switcher_error {
        rows = rows.child(
            text(msg.as_str())
                .font(TextStyle::new(12.0, 400.0))
                .color(p.error)
                .wrap(),
        );
    }

    Dialog::alert("switcher-sheet", &t(K::SwitcherShortcutsTitle))
        .open(st.switcher_sheet)
        .description(&t(K::SwitcherShortcutsHelper))
        .width(560.0)
        .fit()
        .child(rows)
        .footer(row().key("switcher-footer").justify_end().child(ui::button(
            "switcher-restore",
            &t(K::SwitcherShortcutReset),
            false,
            |s: &mut SettingsWin, _tx: &mut Tx| {
                s.panes.general.switcher_error = None;
                s.update(|c| c.switcher_shortcuts.clear());
            },
        )))
        .on_close(|s: &mut SettingsWin| {
            s.panes.general.switcher_sheet = false;
            s.panes.general.recording = None;
            s.panes.general.switcher_error = None;
        })
        .build(k, layer);
}

fn shortcut_chip(s: &SettingsWin) -> El {
    let p = ui::pal();
    let recording = s.panes.general.recording == Some(Recording::Global);
    let label = if recording {
        s.t(K::ShortcutRecordingHint)
    } else if s.settings.global_shortcut.is_empty() {
        s.t(K::ShortcutEmptyPlaceholder)
    } else {
        s.settings.global_shortcut.clone()
    };
    row()
        .key("shortcut-chip")
        .focusable(true)
        .chain_on_key(capture_key)
        .min_w(160.0)
        .h(30.0)
        .px(12.0)
        .center_y()
        .radius(8.0)
        .fill(ui::tint(0.03))
        .border(1.0, if recording { p.accent } else { ui::tint(0.06) })
        .child(
            text(label)
                .font(TextStyle::new(13.6, 400.0))
                .color(if recording { p.text_2 } else { p.text }),
        )
}

fn toggle_recording(s: &mut SettingsWin, tx: &mut Tx, target: Recording) {
    if s.panes.general.recording == Some(target) {
        s.panes.general.recording = None;
    } else {
        s.panes.general.recording = Some(target);
        tx.focus(target.chip_key(), true);
    }
}

/// Key capture for the focused shortcut chip. Escape cancels; Backspace without a modifier clears.
fn capture_key(s: &mut SettingsWin, ev: &KeyEvent, _tx: &mut Tx) -> bool {
    let Some(target) = s.panes.general.recording else {
        return false;
    };
    if matches!(ev.key, Key::Escape) {
        s.panes.general.recording = None;
        return true;
    }
    let cleared =
        matches!(ev.key, Key::Backspace) && !(ev.mods.ctrl || ev.mods.alt || ev.mods.logo);
    match target {
        Recording::Global => {
            if cleared {
                commit_global(s, String::new());
            } else if let Some(accel) = compose(ev) {
                commit_global(s, accel);
            }
        }
        Recording::Switcher(action) => {
            if cleared {
                assign_switcher(s, action, switcher_shortcuts::NONE);
            } else if let Some(raw) = switcher_compose(ev) {
                assign_switcher(s, action, &raw);
            }
        }
    }
    true
}

fn commit_global(s: &mut SettingsWin, value: String) {
    s.panes.general.recording = None;
    s.update(move |c| c.global_shortcut = value);
}

fn assign_switcher(s: &mut SettingsWin, action: &str, shortcut: &str) {
    s.panes.general.recording = None;
    let next = switcher_shortcuts::normalize(shortcut).and_then(|normalized| {
        let mut next = switcher_shortcuts::resolve_or_default(&s.settings.switcher_shortcuts);
        next.insert(action.to_owned(), normalized);
        switcher_shortcuts::resolve(&next)?;
        switcher_shortcuts::normalize_overrides(&next)
    });
    match next {
        Ok(overrides) => {
            s.panes.general.switcher_error = None;
            s.update(move |c| c.switcher_shortcuts = overrides);
        }
        Err(err) => s.panes.general.switcher_error = Some(switcher_error_text(s, &err)),
    }
}

fn switcher_error_text(s: &SettingsWin, err: &SwitcherShortcutError) -> String {
    match err {
        SwitcherShortcutError::UnknownAction(_) => s.t(K::SwitcherShortcutErrorUnknown),
        SwitcherShortcutError::Duplicate => s.t(K::SwitcherShortcutErrorDuplicate),
        SwitcherShortcutError::Reserved(_) => s.t(K::SwitcherShortcutErrorReserved),
        SwitcherShortcutError::Invalid(_) => s.t(K::SwitcherShortcutErrorInvalid),
    }
}

fn action_label(s: &SettingsWin, action: &str) -> String {
    match action {
        "previous" => s.t(K::SwitcherShortcutPrevious),
        "next" => s.t(K::SwitcherShortcutNext),
        other => {
            let n = other.trim_start_matches("select");
            format!("{} {n}", s.t(K::SwitcherShortcutSelect))
        }
    }
}

/// Global shortcut text as GPUI composes it: Ctrl, Shift, Alt, Super, then the key.
fn compose(ev: &KeyEvent) -> Option<String> {
    let key = match &ev.key {
        Key::Text(t) if t == " " => "Space".to_owned(),
        Key::Text(t) if t.len() == 1 && t.chars().all(|c| c.is_ascii_alphanumeric()) => {
            t.to_ascii_uppercase()
        }
        Key::Enter => "Enter".to_owned(),
        Key::Tab => "Tab".to_owned(),
        Key::Function(n) if (1..=12).contains(n) => format!("F{n}"),
        _ => return None,
    };
    let mods = &ev.mods;
    let mut parts = Vec::new();
    if mods.ctrl {
        parts.push("Ctrl");
    }
    if mods.shift {
        parts.push("Shift");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.logo {
        parts.push("Super");
    }
    if parts.is_empty() {
        return None;
    }
    parts.push(&key);
    Some(parts.join("+"))
}

/// Switcher shortcut in the stored form (lowercase, ctrl, alt, shift, key).
fn switcher_compose(ev: &KeyEvent) -> Option<String> {
    let key = match &ev.key {
        Key::Left => "left".to_owned(),
        Key::Right => "right".to_owned(),
        Key::Text(t) if t == "," => ",".to_owned(),
        Key::Text(t) if t.len() == 1 && t.chars().all(|c| c.is_ascii_alphanumeric()) => {
            t.to_ascii_lowercase()
        }
        _ => return None,
    };
    let mods = &ev.mods;
    let mut parts = Vec::new();
    if mods.ctrl {
        parts.push("ctrl");
    }
    if mods.alt {
        parts.push("alt");
    }
    if mods.shift {
        parts.push("shift");
    }
    parts.push(&key);
    Some(parts.join("+"))
}

fn display_shortcut(raw: &str) -> String {
    raw.split('+')
        .map(|part| match part {
            "ctrl" => "Ctrl".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "left" => "Left".to_owned(),
            "right" => "Right".to_owned(),
            single if single.len() == 1 => single.to_ascii_uppercase(),
            other => other.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn prefs_path() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Documents").join("codexbar-preferences.json")
}

fn export_prefs(s: &mut SettingsWin, _tx: &mut Tx) {
    let path = prefs_path();
    let result = PreferencesDocument::from_settings(&Settings::load())
        .map_err(|e| e.to_string())
        .and_then(|doc| doc.write_file(&path).map_err(|e| e.to_string()));
    s.panes.general.transfer = Some(match result {
        Ok(()) => Ok(format!(
            "{} {}",
            s.t(K::PreferencesExportSuccess),
            path.display()
        )),
        Err(e) => Err(e),
    });
}

fn import_prefs(s: &mut SettingsWin, _tx: &mut Tx) {
    let path = prefs_path();
    let result = PreferencesDocument::read_file(&path)
        .map_err(|e| e.to_string())
        .and_then(|doc| {
            let mut imported = Settings::load();
            doc.apply_to(&mut imported).map_err(|e| e.to_string())?;
            Ok(imported)
        });
    s.panes.general.transfer = Some(match result {
        Ok(imported) => {
            s.update(move |c| *c = imported);
            Ok(s.t(K::PreferencesImportSuccess))
        }
        Err(e) => Err(e),
    });
}

fn choose_language(s: &mut SettingsWin, id: &str) {
    s.update(|c| {
        if id == "system" {
            c.ui_language_follows_system = true;
        } else if let Some(lang) = Language::all().iter().find(|l| l.label() == id) {
            c.ui_language = *lang;
            c.ui_language_follows_system = false;
        }
        c.resolve_system_language_with(Language::system());
    });
}

fn choose_currency(s: &mut SettingsWin, id: &str) {
    s.update(|c| c.preferred_currency_code = normalize_preferred_currency(id));
}

fn choose_theme(s: &mut SettingsWin, id: &str) {
    let theme = match id {
        "light" => ThemePreference::Light,
        "dark" => ThemePreference::Dark,
        _ => ThemePreference::Auto,
    };
    s.update(move |c| c.theme = theme);
}

fn choose_refresh(s: &mut SettingsWin, id: &str) {
    if id == "adaptive" {
        s.update(|c| c.adaptive_refresh = true);
        return;
    }
    let Ok(secs) = id.parse::<u64>() else {
        return;
    };
    s.update(move |c| {
        c.adaptive_refresh = false;
        c.refresh_interval_secs = secs;
    });
}

fn choose_low_power(s: &mut SettingsWin, id: &str) {
    let mode = match id {
        "on" => LowPowerModePreference::On,
        "automatic" => LowPowerModePreference::Automatic,
        _ => LowPowerModePreference::Off,
    };
    s.update(move |c| c.low_power_mode_preference = mode);
}
