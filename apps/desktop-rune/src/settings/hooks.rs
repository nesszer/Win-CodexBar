//! Hooks pane: the global enable switch and the rule list, ported from
//! apps/desktop-gpui/src/settings_window/hooks_pane.rs and the Tauri HooksTab.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use codexbar::core::{HookEventType, HookRule, HooksConfig, HooksConfigError, ProviderId};
use codexbar::locale::LocaleKey as K;
use codexbar::settings::Settings;
use rune::edit::TextEdit;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, Tx, col, el, row, text};
use rune_kit::{Kit, TextInput};

use crate::settings::{SettingsWin, ui};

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

/// One editable text box on a rule. Drafts live in [State::drafts] until commit.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Field {
    Threshold(usize),
    Executable(usize),
    Argument(usize, usize),
}

/// This pane's own UI state (open popups, text being edited, scroll). Only this piece edits it.
#[derive(Default)]
pub struct State {
    loaded: bool,
    file_enabled: bool,
    rules: Vec<HookRule>,
    load_error: Option<String>,
    save_error: Option<String>,
    path: Option<PathBuf>,
    drafts: BTreeMap<Field, TextEdit>,
}

static LOAD_REQUESTED: AtomicBool = AtomicBool::new(false);

impl State {
    fn ensure(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        self.path = HooksConfig::path();
        self.reload();
    }

    fn reload(&mut self) {
        self.drafts.clear();
        self.rules.clear();
        self.file_enabled = false;
        self.load_error = None;
        let Some(path) = self.path.clone() else {
            self.load_error = Some("no config folder".to_owned());
            return;
        };
        match HooksConfig::load_existing(&path) {
            Ok(Some(config)) => {
                self.file_enabled = config.enabled;
                self.rules = config.events;
            }
            Ok(None) => {}
            Err(e) => self.load_error = Some(error_text(&e)),
        }
    }

    fn write(&mut self, enabled: Option<bool>) -> Result<(), String> {
        let path = self
            .path
            .clone()
            .ok_or_else(|| "no config folder".to_owned())?;
        let existing = HooksConfig::load_existing(&path).map_err(|e| error_text(&e))?;
        let file_enabled = existing.is_some_and(|config| config.enabled);
        let config = HooksConfig {
            enabled: enabled.unwrap_or(file_enabled),
            events: self.rules.clone(),
        };
        config.validate().map_err(|e| error_text(&e))?;
        config.save_to(&path)?;
        self.file_enabled = config.enabled;
        Ok(())
    }
}

/// Load the hooks file once, off the render path. The view can't mutate state, so the
/// load runs on a thread that reports back through the window handle.
fn request_load(s: &SettingsWin) {
    if s.panes.hooks.loaded || LOAD_REQUESTED.load(Ordering::Acquire) {
        return;
    }
    let Some(handle) = super::handle() else {
        return;
    };
    LOAD_REQUESTED.store(true, Ordering::Release);
    std::thread::spawn(move || {
        handle.update(|s: &mut SettingsWin, _tx: &mut Tx| s.panes.hooks.ensure());
    });
}

fn error_text(error: &HooksConfigError) -> String {
    match error {
        HooksConfigError::Unreadable(message) | HooksConfigError::Unwritable(message) => {
            message.clone()
        }
        other => other.to_string(),
    }
}

fn persist(s: &mut SettingsWin, enabled: Option<bool>) {
    match s.panes.hooks.write(enabled) {
        Ok(()) => {
            s.panes.hooks.save_error = None;
            if let Some(on) = enabled.filter(|on| *on != s.settings.hooks_enabled) {
                s.update(move |c: &mut Settings| c.hooks_enabled = on);
            }
        }
        Err(e) => {
            eprintln!("hooks: save: {e}");
            s.panes.hooks.save_error = Some(e);
        }
    }
}

fn set_enabled(s: &mut SettingsWin, on: bool) {
    if s.panes.hooks.load_error.is_some() {
        return;
    }
    flush_drafts(s);
    persist(s, Some(on));
}

fn edit_rules(s: &mut SettingsWin, change: impl FnOnce(&mut Vec<HookRule>)) {
    if s.panes.hooks.load_error.is_some() {
        return;
    }
    flush_drafts(s);
    change(&mut s.panes.hooks.rules);
    persist(s, None);
}

/// Apply every pending draft to the rules without saving. Callers save once afterwards.
fn flush_drafts(s: &mut SettingsWin) {
    let hooks = &mut s.panes.hooks;
    for (field, draft) in std::mem::take(&mut hooks.drafts) {
        apply(&mut hooks.rules, field, &draft.display_plain());
    }
}

fn commit_text(s: &mut SettingsWin, field: Field) {
    if s.panes.hooks.load_error.is_some() {
        return;
    }
    let Some(draft) = s.panes.hooks.drafts.remove(&field) else {
        return;
    };
    if apply(&mut s.panes.hooks.rules, field, &draft.display_plain()) {
        persist(s, None);
    }
}

fn set<T: PartialEq>(slot: &mut T, next: T) -> bool {
    let changed = *slot != next;
    *slot = next;
    changed
}

fn apply(rules: &mut [HookRule], field: Field, draft: &str) -> bool {
    match field {
        Field::Threshold(i) => rules.get_mut(i).is_some_and(|rule| {
            set(
                &mut rule.threshold,
                threshold_fraction(&threshold_text(draft)),
            )
        }),
        Field::Executable(i) => rules
            .get_mut(i)
            .is_some_and(|rule| set(&mut rule.executable, PathBuf::from(draft.trim()))),
        Field::Argument(i, j) => rules
            .get_mut(i)
            .and_then(|rule| rule.arguments.get_mut(j))
            .is_some_and(|argument| set(argument, draft.to_owned())),
    }
}

fn accepts_threshold_char(c: char) -> bool {
    c.is_ascii_digit() || c == '.'
}

fn threshold_text(text: &str) -> String {
    text.chars()
        .filter(|c| accepts_threshold_char(*c))
        .collect()
}

/// Percent text to the stored fraction, clamped to 1%..100%. Empty or invalid text clears the threshold.
fn threshold_fraction(text: &str) -> Option<f64> {
    let value = text.trim().parse::<f64>().ok()?;
    value.is_finite().then(|| (value / 100.0).clamp(0.01, 1.0))
}

fn threshold_percent(fraction: Option<f64>) -> String {
    fraction.map_or_else(String::new, |f| {
        format!("{}", (f * 100.0 * 100.0).round() / 100.0)
    })
}

fn rule_event(event: Option<HookEventType>, events: &[HookEventType]) -> HookEventType {
    event
        .or_else(|| events.first().copied())
        .unwrap_or(HookEventType::QuotaReached)
}

fn can_add_rule(count: usize) -> bool {
    count < HooksConfig::MAX_RULES
}

fn can_add_argument(count: usize) -> bool {
    count < HookRule::MAX_ARGUMENTS
}

fn new_hook_rule() -> HookRule {
    HookRule {
        enabled: true,
        event: Some(HookEventType::QuotaReached),
        events: Vec::new(),
        provider: None,
        threshold: None,
        executable: PathBuf::new(),
        arguments: Vec::new(),
        timeout_secs: 10,
    }
}

fn provider_name(id: &str) -> String {
    ProviderId::all()
        .iter()
        .find(|provider| provider.cli_name() == id)
        .map_or_else(
            || id.to_owned(),
            |provider| provider.display_name().to_owned(),
        )
}

/// Select ids are "<rule index>|<value>", so one fn pointer can serve every rule.
fn split_id(id: &str) -> Option<(usize, &str)> {
    let (index, rest) = id.split_once('|')?;
    Some((index.parse().ok()?, rest))
}

fn choose_event(s: &mut SettingsWin, id: &str) {
    let Some((i, name)) = split_id(id) else {
        return;
    };
    let Some(event) = HookEventType::parse(name) else {
        return;
    };
    edit_rules(s, move |rules: &mut Vec<HookRule>| {
        if let Some(rule) = rules.get_mut(i) {
            rule.event = Some(event);
            rule.events.clear();
        }
    });
}

fn choose_provider(s: &mut SettingsWin, id: &str) {
    let Some((i, raw)) = split_id(id) else {
        return;
    };
    let provider = (!raw.is_empty()).then(|| raw.to_owned());
    edit_rules(s, move |rules: &mut Vec<HookRule>| {
        if let Some(rule) = rules.get_mut(i) {
            rule.provider = provider;
        }
    });
}

fn delete_rule(s: &mut SettingsWin, i: usize) {
    edit_rules(s, move |rules: &mut Vec<HookRule>| {
        if i < rules.len() {
            rules.remove(i);
        }
    });
}

fn add_argument(s: &mut SettingsWin, i: usize) {
    edit_rules(s, move |rules: &mut Vec<HookRule>| {
        if let Some(rule) = rules.get_mut(i) {
            if can_add_argument(rule.arguments.len()) {
                rule.arguments.push(String::new());
            }
        }
    });
}

fn delete_argument(s: &mut SettingsWin, i: usize, j: usize) {
    edit_rules(s, move |rules: &mut Vec<HookRule>| {
        if let Some(rule) = rules.get_mut(i) {
            if j < rule.arguments.len() {
                rule.arguments.remove(j);
            }
        }
    });
}

fn toggle_rule(s: &mut SettingsWin, i: usize) {
    edit_rules(s, move |rules: &mut Vec<HookRule>| {
        if let Some(rule) = rules.get_mut(i) {
            rule.enabled = !rule.enabled;
        }
    });
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    request_load(s);
    let hooks = &s.panes.hooks;
    let locked = hooks.load_error.is_some();
    let settings_on = s.settings.hooks_enabled;
    let on = settings_on && hooks.file_enabled;
    let partly_on = settings_on != hooks.file_enabled;

    let enable_title = s.t(K::TabHooks);
    let enable_label = s.t(K::HooksEnableLabel);
    let enable_subtitle = s.t(K::HooksEnableSubtitle);
    let mut enable_fields = vec![
        ui::field(
            "hooks-enable-row",
            &enable_label,
            Some(enable_subtitle.as_str()),
            switch(
                "hooks-enabled",
                &enable_label,
                on,
                !locked,
                move |s: &mut SettingsWin| set_enabled(s, !on),
            ),
        ),
        note_row(&s.t(K::HooksTrustWarning)),
    ];
    if partly_on {
        enable_fields.push(note_row(&s.t(K::HooksPartlyOn)));
    }
    let enable_group = ui::group(
        "hooks-enable",
        Some(enable_title.as_str()),
        enable_fields,
        None,
    );

    let rules_title = s.t(K::HooksRulesHeader);
    let footer = hooks
        .path
        .as_ref()
        .map(|path| ui::note(&s.tf(K::HooksRulesFooter, &[path.display().to_string().as_str()])));
    let mut rule_fields = Vec::new();
    match &hooks.load_error {
        Some(error) => rule_fields.push(error_note(&s.tf(K::HooksLoadError, &[error.as_str()]))),
        None if hooks.rules.is_empty() => rule_fields.push(note_row(&s.t(K::HooksEmpty))),
        None => {}
    }
    for (i, rule) in hooks.rules.iter().enumerate() {
        rule_fields.push(rule_row(s, k, layer, i, rule, locked));
    }
    rule_fields.push(el().py(10.0).child(action(
        "hooks-add-rule",
        &format!("+ {}", s.t(K::HooksAddRule)),
        !locked && can_add_rule(hooks.rules.len()),
        |s: &mut SettingsWin| {
            edit_rules(s, |rules: &mut Vec<HookRule>| {
                if can_add_rule(rules.len()) {
                    rules.push(new_hook_rule());
                }
            })
        },
    )));
    if let Some(error) = &hooks.save_error {
        rule_fields.push(error_note(&s.tf(K::HooksSaveError, &[error.as_str()])));
    }
    let rules_group = ui::group(
        "hooks-rules",
        Some(rules_title.as_str()),
        rule_fields,
        footer,
    );

    col()
        .key("hooks")
        .gap(16.0)
        .child(enable_group)
        .child(rules_group)
}

fn rule_row(
    s: &SettingsWin,
    k: &Kit,
    layer: &mut Vec<El>,
    i: usize,
    rule: &HookRule,
    locked: bool,
) -> El {
    let event = rule_event(rule.event, &rule.events);
    let event_options: Vec<(String, String)> = HookEventType::ALL
        .iter()
        .map(|e| (format!("{i}|{}", e.as_str()), e.as_str().to_owned()))
        .collect();
    let mut provider_options = vec![(format!("{i}|"), s.t(K::HooksAnyProvider))];
    let all = ProviderId::all();
    provider_options.extend(
        all.iter()
            .map(|p| (format!("{i}|{}", p.cli_name()), provider_name(p.cli_name()))),
    );
    if let Some(raw) = rule.provider.as_deref() {
        if !all.iter().any(|p| p.cli_name() == raw) {
            provider_options.push((format!("{i}|{raw}"), raw.to_owned()));
        }
    }
    let provider_current = format!("{i}|{}", rule.provider.as_deref().unwrap_or(""));

    let header = row()
        .key(format!("hook-{i}-header"))
        .gap(8.0)
        .center_y()
        .child(switch(
            &format!("hook-{i}-enabled"),
            &s.t(K::HooksRuleEnabled),
            rule.enabled,
            !locked,
            move |s: &mut SettingsWin| toggle_rule(s, i),
        ))
        .child(labelled_select(
            k,
            layer,
            &format!("hook-{i}-event"),
            &s.t(K::HooksEvent),
            &event_options,
            &format!("{i}|{}", event.as_str()),
            choose_event,
        ))
        .child(labelled_select(
            k,
            layer,
            &format!("hook-{i}-provider"),
            &s.t(K::HooksProvider),
            &provider_options,
            &provider_current,
            choose_provider,
        ))
        .child(el().grow(1.0))
        .child(action(
            &format!("hook-{i}-delete"),
            &s.t(K::HooksDeleteRule),
            !locked,
            move |s: &mut SettingsWin| delete_rule(s, i),
        ));

    let mut card = col()
        .key(format!("hook-{i}"))
        .gap(10.0)
        .py(10.0)
        .child(header);
    if event == HookEventType::QuotaLow {
        let threshold = text_input(
            s,
            k,
            Field::Threshold(i),
            threshold_percent(rule.threshold),
            "",
            Some(64.0),
            locked,
        );
        card = card.child(
            row()
                .key(format!("hook-{i}-threshold"))
                .gap(6.0)
                .center_y()
                .child(label(&s.t(K::HooksThreshold)))
                .child(threshold)
                .child(label("%")),
        );
    }

    let executable = text_input(
        s,
        k,
        Field::Executable(i),
        rule.executable.display().to_string(),
        &s.t(K::HooksExecutablePlaceholder),
        None,
        locked,
    );
    card = card.child(
        col()
            .key(format!("hook-{i}-executable"))
            .gap(6.0)
            .child(label(&s.t(K::HooksExecutable)))
            .child(executable),
    );

    let mut arguments = col().key(format!("hook-{i}-arguments")).gap(6.0).child(
        row()
            .gap(8.0)
            .center_y()
            .child(label(&s.t(K::HooksArguments)))
            .child(el().grow(1.0))
            .child(action(
                &format!("hook-{i}-add-argument"),
                &format!("+ {}", s.t(K::HooksAddArgument)),
                !locked && can_add_argument(rule.arguments.len()),
                move |s: &mut SettingsWin| add_argument(s, i),
            )),
    );
    for (j, argument) in rule.arguments.iter().enumerate() {
        let input = text_input(
            s,
            k,
            Field::Argument(i, j),
            argument.clone(),
            &s.t(K::HooksArgument),
            None,
            locked,
        );
        arguments = arguments.child(
            row()
                .key(format!("hook-{i}-argument-{j}"))
                .gap(8.0)
                .center_y()
                .child(el().grow(1.0).child(input))
                .child(action(
                    &format!("hook-{i}-delete-argument-{j}"),
                    &s.t(K::HooksDeleteArgument),
                    !locked,
                    move |s: &mut SettingsWin| delete_argument(s, i, j),
                )),
        );
    }
    card.child(arguments)
}

/// A text box whose edits go to [State::drafts]; the draft is saved on Enter or on blur.
fn text_input(
    s: &SettingsWin,
    k: &Kit,
    field: Field,
    stored: String,
    placeholder: &str,
    width: Option<f32>,
    locked: bool,
) -> El {
    let shown = s
        .panes
        .hooks
        .drafts
        .get(&field)
        .map_or_else(|| stored.clone(), |draft| draft.display_plain());
    TextInput::new(&TextEdit::new(shown))
        .placeholder(placeholder)
        .width(width)
        .read_only(locked)
        .on_edit(move |s: &mut SettingsWin| {
            s.panes
                .hooks
                .drafts
                .entry(field)
                .or_insert_with(|| TextEdit::new(stored.clone()))
        })
        .on_submit(move |s: &mut SettingsWin, _tx: &mut Tx| commit_text(s, field))
        .on_blur(move |s: &mut SettingsWin, _tx: &mut Tx| commit_text(s, field))
        .build(k)
}

fn label(content: &str) -> El {
    text(content)
        .font(TextStyle::new(13.0, 400.0))
        .color(ui::pal().text_2)
}

/// A note inside a group box, padded like the group's rows.
fn note_row(content: &str) -> El {
    el().py(10.0).child(ui::note(content))
}

fn error_note(content: &str) -> El {
    el().py(10.0).child(
        text(content)
            .font(TextStyle::new(12.0, 400.0))
            .color(ui::pal().error)
            .wrap(),
    )
}

/// The enable and per-rule switch. Same look as [ui::toggle], but takes a closure.
fn switch(
    key: &str,
    label: &str,
    on: bool,
    enabled: bool,
    flip: impl Fn(&mut SettingsWin) + Send + Sync + 'static,
) -> El {
    let p = ui::pal();
    let (track, knob) = if on {
        (p.accent, Color::srgb(0xffffff))
    } else {
        (ui::tint(0.16), p.control)
    };
    let track = if enabled { track } else { track.alpha(0.4) };
    let knob_x = if on { 16.0 } else { 2.0 };
    let switch_el = el()
        .key(key.to_owned())
        .role("switch")
        .label(label)
        .checked(on)
        .size(32.0, 18.0)
        .radius(9.0)
        .fill(track)
        .child(
            el().key("knob")
                .size(14.0, 14.0)
                .absolute(knob_x, 2.0)
                .radius(7.0)
                .fill(knob),
        );
    if enabled {
        switch_el
            .focusable(true)
            .on_press(move |s: &mut SettingsWin| flip(s))
    } else {
        switch_el
    }
}

/// A text button. Disabled buttons are dimmed and have no press handler.
fn action(
    key: &str,
    label: &str,
    enabled: bool,
    on: impl Fn(&mut SettingsWin) + Send + Sync + 'static,
) -> El {
    let p = ui::pal();
    let text_color = if enabled { p.text } else { p.text.alpha(0.4) };
    let button = el()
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
    let button = if enabled {
        button
            .focusable(true)
            .hover(ui::tint(0.14))
            .on_press(move |s: &mut SettingsWin| on(s))
    } else {
        button
    };
    button.child(
        text(label)
            .key("label")
            .font(TextStyle::new(12.5, 600.0))
            .color(text_color)
            .a11y_hidden(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_text_maps_percent_to_fraction() {
        assert_eq!(threshold_fraction(""), None);
        assert_eq!(threshold_fraction("   "), None);
        assert_eq!(threshold_fraction("abc"), None);
        assert_eq!(threshold_fraction("inf"), None);
        assert_eq!(threshold_fraction("90"), Some(0.9));
        assert_eq!(threshold_fraction(" 45.5 "), Some(0.455));
        assert_eq!(threshold_fraction("150"), Some(1.0));
        assert_eq!(threshold_fraction("0"), Some(0.01));
    }

    #[test]
    fn threshold_fraction_shows_back_as_percent() {
        assert_eq!(threshold_percent(None), "");
        assert_eq!(threshold_percent(Some(0.9)), "90");
        assert_eq!(threshold_percent(Some(0.125)), "12.5");
    }

    #[test]
    fn rule_event_prefers_event_then_first_list_entry() {
        assert_eq!(
            rule_event(
                Some(HookEventType::QuotaLow),
                &[HookEventType::UsageUpdated]
            ),
            HookEventType::QuotaLow
        );
        assert_eq!(
            rule_event(None, &[HookEventType::UsageUpdated]),
            HookEventType::UsageUpdated
        );
        assert_eq!(rule_event(None, &[]), HookEventType::QuotaReached);
    }

    #[test]
    fn event_names_round_trip() {
        for event in HookEventType::ALL {
            let parsed = HookEventType::parse(event.as_str());
            assert_eq!(parsed.map(|e| e.as_str()), Some(event.as_str()));
        }
    }

    #[test]
    fn caps_match_the_backend() {
        assert!(can_add_rule(31));
        assert!(!can_add_rule(32));
        assert!(can_add_argument(31));
        assert!(!can_add_argument(32));
    }

    #[test]
    fn threshold_field_takes_digits_and_dot_only() {
        assert!(accepts_threshold_char('7'));
        assert!(accepts_threshold_char('.'));
        assert!(!accepts_threshold_char('-'));
        assert!(!accepts_threshold_char('a'));
    }

    #[test]
    fn provider_name_uses_display_name_or_raw_id() {
        let all = ProviderId::all();
        let p = &all[0];
        assert_eq!(provider_name(p.cli_name()), p.display_name());
        assert_eq!(provider_name("unknown-id"), "unknown-id");
    }

    #[test]
    fn unreadable_file_reports_its_message() {
        assert_eq!(
            error_text(&HooksConfigError::Unreadable("bad json".into())),
            "bad json"
        );
    }

    #[test]
    fn threshold_text_keeps_digits_and_dot() {
        assert_eq!(threshold_text("9a0.5-%"), "90.5");
        assert_eq!(threshold_text(""), "");
    }
}
