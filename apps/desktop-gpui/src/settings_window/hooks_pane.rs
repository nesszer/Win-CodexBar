//! Hooks pane (apps/desktop-tauri/src/surfaces/settings/tabs/HooksTab.tsx,
//! backend apps/desktop-tauri/src-tauri/src/commands/hooks.rs).
//!
//! Ported: the Enable hooks switch (writes hooks.json and the master setting),
//! the trust warning, the partly-on note, the Rules group with its footer path,
//! the empty, load-error and save-error states, and each rule row: enabled
//! switch, event picker, quota_low threshold field, provider picker, executable
//! field, argument list (add, edit, remove), delete rule, and add rule. Caps
//! match the backend: 32 rules and 32 arguments per rule.
//!
//! Not ported: the Tauri IPC round trip and its queued async saves (this pane
//! reads and writes hooks.json on the UI thread; the file is small). A text
//! field commits on Enter or when another control is clicked, not on blur;
//! Escape discards the edit. Icons are text marks and the clear glyph, because
//! the assets have no trash, minus or warning svg. The provider picker lists
//! every provider, not only the enabled ones.
use super::*;
use codexbar::core::{HookEventType, HookRule, HooksConfig, HooksConfigError};

/// Caps the backend enforces (rust/src/core/hooks.rs).
const MAX_RULES: usize = 32;
const MAX_ARGUMENTS: usize = 32;
const DEFAULT_TIMEOUT_SECS: u64 = 10;
const WARNING_YELLOW: u32 = 0xffd60a;

#[derive(Clone, Copy, PartialEq, Eq)]
enum HooksMenu {
    Event(usize),
    Provider(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HooksField {
    Threshold(usize),
    Executable(usize),
    Argument(usize, usize),
}

#[derive(Clone)]
enum HooksPick {
    Event(usize, HookEventType),
    Provider(usize, Option<String>),
}

pub(crate) struct HooksState {
    loaded: bool,
    focus: FocusHandle,
    path: Option<PathBuf>,
    file_enabled: bool,
    rules: Vec<HookRule>,
    load_error: Option<String>,
    save_error: Option<String>,
    menu: Option<HooksMenu>,
    edit: Option<(HooksField, String)>,
}

impl HooksState {
    pub(crate) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self {
            loaded: false,
            focus: cx.focus_handle(),
            path: None,
            file_enabled: false,
            rules: Vec::new(),
            load_error: None,
            save_error: None,
            menu: None,
            edit: None,
        }
    }
}

/// Threshold text (percent) to the stored fraction. Blank or non-numeric is None;
/// the value is clamped to 1..=100 percent, as the Tauri pane does.
fn threshold_fraction(text: &str) -> Option<f64> {
    let value: f64 = text.trim().parse().ok()?;
    value.is_finite().then(|| value.clamp(1.0, 100.0) / 100.0)
}

/// Stored fraction to the percent text shown in the field.
fn threshold_percent(threshold: Option<f64>) -> String {
    match threshold {
        None => String::new(),
        Some(t) => format!("{}", (t * 100_000.0).round() / 1000.0),
    }
}

/// The event a rule shows: its `event`, else its first list entry, else quota_reached.
fn rule_event(event: Option<HookEventType>, events: &[HookEventType]) -> HookEventType {
    event
        .or_else(|| events.first().copied())
        .unwrap_or(HookEventType::QuotaReached)
}

fn accepts_threshold_char(c: char) -> bool {
    c.is_ascii_digit() || c == '.'
}

fn can_add_rule(count: usize) -> bool {
    count < MAX_RULES
}

fn can_add_argument(count: usize) -> bool {
    count < MAX_ARGUMENTS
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
        timeout_secs: DEFAULT_TIMEOUT_SECS,
    }
}

/// Provider id to its display name; an id the app doesn't know is shown raw.
fn provider_name(id: &str) -> String {
    ProviderId::from_cli_name(id)
        .map(|p| p.display_name().to_string())
        .unwrap_or_else(|| id.to_string())
}

fn error_text(err: &HooksConfigError) -> String {
    match err {
        HooksConfigError::Unreadable(msg) | HooksConfigError::Unwritable(msg) => msg.clone(),
        _ => "hooks.json is invalid".to_string(),
    }
}

impl SettingsView {
    pub(crate) fn hooks_ensure(&mut self, _cx: &mut Context<Self>) {
        if self.hooks.loaded {
            return;
        }
        self.hooks.loaded = true;
        self.hooks.path = HooksConfig::path();
        self.hooks_reload();
    }

    /// Reads hooks.json. An unreadable file locks the rules so it is never overwritten.
    fn hooks_reload(&mut self) {
        let state = &mut self.hooks;
        state.rules.clear();
        state.file_enabled = false;
        state.load_error = None;
        let Some(path) = state.path.clone() else {
            state.load_error = Some("no config folder".to_string());
            return;
        };
        match HooksConfig::load_existing(&path) {
            Ok(Some(config)) => {
                state.file_enabled = config.enabled;
                state.rules = config.events;
            }
            Ok(None) => {}
            Err(err) => state.load_error = Some(error_text(&err)),
        }
    }

    /// Writes hooks.json. Refuses to write over a file it could not read.
    fn hooks_write(&mut self, enabled: Option<bool>) -> Result<(), String> {
        let path = self
            .hooks
            .path
            .clone()
            .ok_or_else(|| "no config folder".to_string())?;
        let existing = HooksConfig::load_existing(&path).map_err(|err| error_text(&err))?;
        let file_enabled = existing.as_ref().is_some_and(|c| c.enabled);
        let config = HooksConfig {
            enabled: enabled.unwrap_or(file_enabled),
            events: self.hooks.rules.clone(),
        };
        config.validate().map_err(|err| error_text(&err))?;
        config.save_to(&path)?;
        self.hooks.file_enabled = config.enabled;
        Ok(())
    }

    /// Saves the rules, and the master setting when `enabled` is given.
    fn hooks_persist(&mut self, enabled: Option<bool>, cx: &mut Context<Self>) {
        self.hooks.save_error = None;
        match self.hooks_write(enabled) {
            Ok(()) => {
                if let Some(on) = enabled
                    && self.settings.hooks_enabled != on
                {
                    self.update(cx, |s| s.hooks_enabled = on);
                }
            }
            Err(message) => self.hooks.save_error = Some(message),
        }
        cx.notify();
    }

    /// Applies a pending text edit (Enter, or another control was clicked).
    fn hooks_commit_edit(&mut self, cx: &mut Context<Self>) {
        let Some((field, draft)) = self.hooks.edit.take() else {
            return;
        };
        let rules = &mut self.hooks.rules;
        let changed = match field {
            HooksField::Threshold(i) => rules.get_mut(i).is_some_and(|rule| {
                let value = threshold_fraction(&draft);
                std::mem::replace(&mut rule.threshold, value) != value
            }),
            HooksField::Executable(i) => rules.get_mut(i).is_some_and(|rule| {
                let next = PathBuf::from(draft.trim());
                let changed = rule.executable != next;
                rule.executable = next;
                changed
            }),
            HooksField::Argument(i, j) => rules
                .get_mut(i)
                .and_then(|rule| rule.arguments.get_mut(j))
                .is_some_and(|arg| {
                    let changed = *arg != draft;
                    *arg = draft;
                    changed
                }),
        };
        if changed {
            self.hooks_persist(None, cx);
        }
    }

    fn hooks_stored(&self, field: HooksField) -> String {
        let rules = &self.hooks.rules;
        match field {
            HooksField::Threshold(i) => {
                threshold_percent(rules.get(i).and_then(|rule| rule.threshold))
            }
            HooksField::Executable(i) => rules
                .get(i)
                .map(|rule| rule.executable.to_string_lossy().into_owned())
                .unwrap_or_default(),
            HooksField::Argument(i, j) => rules
                .get(i)
                .and_then(|rule| rule.arguments.get(j))
                .cloned()
                .unwrap_or_default(),
        }
    }

    fn hooks_begin_edit(&mut self, field: HooksField, window: &mut Window, cx: &mut Context<Self>) {
        if self.hooks.load_error.is_some() {
            return;
        }
        window.focus(&self.hooks.focus, cx);
        if self.hooks.edit.as_ref().is_some_and(|(f, _)| *f == field) {
            return;
        }
        self.hooks_commit_edit(cx);
        self.hooks.edit = Some((field, self.hooks_stored(field)));
        cx.notify();
    }

    fn hooks_key(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(field) = self.hooks.edit.as_ref().map(|(f, _)| *f) else {
            return;
        };
        let k = &ev.keystroke;
        let key: &str = &k.key;
        match key {
            "enter" => self.hooks_commit_edit(cx),
            "escape" => {
                self.hooks.edit = None;
                self.hooks.menu = None;
            }
            "backspace" => {
                if let Some((_, draft)) = self.hooks.edit.as_mut() {
                    draft.pop();
                }
            }
            _ => {
                let typed = if k.modifiers.control && key == "v" {
                    cx.read_from_clipboard()
                        .and_then(|c| c.text())
                        .unwrap_or_default()
                } else if !k.modifiers.control && !k.modifiers.platform {
                    k.key_char
                        .as_ref()
                        .map(|c| c.to_string())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let threshold = matches!(field, HooksField::Threshold(_));
                let typed: String = typed
                    .chars()
                    .filter(|c| *c != '\n' && *c != '\r')
                    .filter(|c| !threshold || accepts_threshold_char(*c))
                    .collect();
                if let Some((_, draft)) = self.hooks.edit.as_mut() {
                    draft.push_str(&typed);
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Runs one rule change after any pending text edit, then saves.
    fn hooks_edit_rules(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Vec<HookRule>),
    ) {
        if self.hooks.load_error.is_some() {
            return;
        }
        self.hooks_commit_edit(cx);
        self.hooks.menu = None;
        change(&mut self.hooks.rules);
        self.hooks_persist(None, cx);
    }

    fn hooks_pick(&mut self, pick: HooksPick, cx: &mut Context<Self>) {
        match pick {
            HooksPick::Event(i, event) => self.hooks_edit_rules(cx, move |rules| {
                if let Some(rule) = rules.get_mut(i) {
                    rule.event = Some(event);
                    rule.events.clear();
                }
            }),
            HooksPick::Provider(i, provider) => self.hooks_edit_rules(cx, move |rules| {
                if let Some(rule) = rules.get_mut(i) {
                    rule.provider = provider;
                }
            }),
        }
    }

    fn hooks_open_menu(&mut self, menu: HooksMenu, cx: &mut Context<Self>) {
        if self.hooks.load_error.is_some() {
            return;
        }
        self.hooks_commit_edit(cx);
        self.hooks.menu = Some(menu);
        cx.notify();
    }

    fn hooks_set_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.hooks.load_error.is_some() {
            return;
        }
        self.hooks_commit_edit(cx);
        self.hooks.menu = None;
        self.hooks_persist(Some(on), cx);
    }

    fn hooks_key_row(text: SharedString) -> Div {
        div()
            .py(px(8.0))
            .text_size(px(12.0))
            .line_height(px(16.8))
            .text_color(rgb(TEXT_2))
            .child(text)
    }

    fn hooks_switch(key: SharedString, on: bool, disabled: bool) -> Stateful<Div> {
        div()
            .id(key)
            .relative()
            .flex_none()
            .w(px(32.0))
            .h(px(18.0))
            .rounded(px(9.0))
            .when(on, |d| d.bg(rgb(ACCENT)))
            .when(!on, |d| d.bg(white(0.16)))
            .when(disabled, |d| d.opacity(0.5))
            .child(
                div()
                    .absolute()
                    .top(px(1.0))
                    .left(px(if on { 15.0 } else { 1.0 }))
                    .size(px(16.0))
                    .rounded(px(8.0))
                    .bg(rgb(0xe8e8ea)),
            )
    }

    fn hooks_link(key: SharedString, label: SharedString, disabled: bool) -> Stateful<Div> {
        div()
            .id(key)
            .py(px(4.0))
            .text_size(px(12.5))
            .text_color(rgb(ACCENT))
            .when(disabled, |d| d.opacity(0.4))
            .child(label)
    }

    fn hooks_icon(key: SharedString, destructive: bool, disabled: bool) -> Stateful<Div> {
        div()
            .id(key)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(22.0))
            .rounded(px(5.0))
            .when(disabled, |d| d.opacity(0.4))
            .hover(|s| s.bg(white(0.08)))
            .child(
                svg()
                    .path("icons/clear.svg")
                    .size(px(12.0))
                    .text_color(rgb(if destructive { ERROR } else { TEXT_2 })),
            )
    }

    fn hooks_warning_mark() -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(14.0))
            .rounded(px(7.0))
            .border_1()
            .border_color(rgb(WARNING_YELLOW))
            .text_size(px(10.0))
            .font_weight(FontWeight(700.0))
            .text_color(rgb(WARNING_YELLOW))
            .child("!")
    }

    fn hooks_select_trigger(
        key: SharedString,
        label: SharedString,
        width: f32,
        disabled: bool,
    ) -> Stateful<Div> {
        div()
            .id(key)
            .relative()
            .flex()
            .items_center()
            .h(px(28.0))
            .w(px(width))
            .pl(px(11.0))
            .pr(px(29.0))
            .rounded(px(5.0))
            .border_1()
            .border_color(white(0.08))
            .bg(white(0.05))
            .text_size(px(12.5))
            .text_color(rgb(TEXT))
            .when(disabled, |d| d.opacity(0.5))
            .child(
                div()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(label),
            )
            .child(
                svg()
                    .path("icons/select-chevron.svg")
                    .absolute()
                    .right(px(9.0))
                    .top(px(10.0))
                    .size(px(8.0))
                    .text_color(rgb(TEXT_2)),
            )
    }

    /// The open option list. A click outside it closes it.
    fn hooks_menu(
        &self,
        key: String,
        items: Vec<(HooksPick, SharedString, bool)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows: Vec<Stateful<Div>> = items
            .into_iter()
            .enumerate()
            .map(|(n, (pick, label, selected))| {
                div()
                    .id(SharedString::from(format!("{key}-opt-{n}")))
                    .flex()
                    .items_center()
                    .justify_between()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(4.0))
                    .text_size(px(12.5))
                    .text_color(rgb(TEXT))
                    .hover(|s| s.bg(white(0.08)))
                    .child(label)
                    .when(selected, |d| {
                        d.child(
                            svg()
                                .path("icons/menu-check.svg")
                                .size(px(12.0))
                                .text_color(rgb(TEXT)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.hooks_pick(pick.clone(), cx)))
            })
            .collect();
        deferred(
            anchored()
                .anchor(gpui::Anchor::TopRight)
                .snap_to_window_with_margin(px(8.0))
                .child(
                    div()
                        .occlude()
                        .min_w(px(180.0))
                        .p(px(4.0))
                        .rounded(px(8.0))
                        .bg(rgb(MENU_BG))
                        .border_1()
                        .border_color(white(0.08))
                        .flex()
                        .flex_col()
                        .children(rows)
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.hooks.menu = None;
                            cx.notify();
                        })),
                ),
        )
        .with_priority(1)
        .into_any_element()
    }

    /// A text field. It shows the draft while it is being edited.
    fn hooks_input(
        &self,
        key: String,
        field: HooksField,
        placeholder: SharedString,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let draft = self
            .hooks
            .edit
            .as_ref()
            .filter(|(f, _)| *f == field)
            .map(|(_, d)| d.clone());
        let editing = draft.is_some();
        let value = draft.unwrap_or_else(|| self.hooks_stored(field));
        let mut input = div()
            .id(SharedString::from(key))
            .flex_1()
            .min_w(px(0.0))
            .h(px(28.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(white(0.06))
            .bg(white(0.03))
            .text_size(px(12.5))
            .text_color(rgb(TEXT))
            .when(editing, |d| d.border_color(rgb(ACCENT)))
            .when(locked, |d| d.opacity(0.5))
            .on_click(
                cx.listener(move |this, _, window, cx| this.hooks_begin_edit(field, window, cx)),
            );
        input = if value.is_empty() && !editing {
            input.child(div().text_color(white(0.35)).child(placeholder))
        } else {
            input.child(div().overflow_hidden().whitespace_nowrap().child(value))
        };
        input.into_any_element()
    }

    fn hooks_rule_row(
        &self,
        i: usize,
        rule: &HookRule,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let event = rule_event(rule.event, &rule.events);
        let event_items: Vec<(HooksPick, SharedString, bool)> = HookEventType::ALL
            .iter()
            .map(|e| {
                (
                    HooksPick::Event(i, *e),
                    SharedString::from(e.as_str()),
                    e.as_str() == event.as_str(),
                )
            })
            .collect();
        let current = rule.provider.clone();
        let mut provider_items = vec![(
            HooksPick::Provider(i, None),
            self.t(K::HooksAnyProvider),
            current.is_none(),
        )];
        for p in ProviderId::all() {
            let cli = p.cli_name();
            provider_items.push((
                HooksPick::Provider(i, Some(cli.to_string())),
                SharedString::from(p.display_name()),
                current.as_deref() == Some(cli),
            ));
        }
        if let Some(raw) = &current
            && ProviderId::from_cli_name(raw).is_none()
        {
            provider_items.push((
                HooksPick::Provider(i, Some(raw.to_string())),
                SharedString::from(raw.clone()),
                true,
            ));
        }
        let provider_label = match &current {
            None => self.t(K::HooksAnyProvider),
            Some(raw) => SharedString::from(provider_name(raw)),
        };

        let enabled_toggle = Self::hooks_switch(
            SharedString::from(format!("hooks-rule-enabled-{i}")),
            rule.enabled,
            locked,
        )
        .when(!locked, |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                this.hooks_edit_rules(cx, move |rules| {
                    if let Some(r) = rules.get_mut(i) {
                        r.enabled = !r.enabled;
                    }
                })
            }))
        });
        let event_trigger = Self::hooks_select_trigger(
            SharedString::from(format!("hooks-event-{i}")),
            SharedString::from(event.as_str()),
            150.0,
            locked,
        )
        .when(!locked, |d| {
            d.on_click(
                cx.listener(move |this, _, _, cx| this.hooks_open_menu(HooksMenu::Event(i), cx)),
            )
        });
        let provider_trigger = Self::hooks_select_trigger(
            SharedString::from(format!("hooks-provider-{i}")),
            provider_label,
            180.0,
            locked,
        )
        .when(!locked, |d| {
            d.on_click(
                cx.listener(move |this, _, _, cx| this.hooks_open_menu(HooksMenu::Provider(i), cx)),
            )
        });
        let delete = Self::hooks_icon(
            SharedString::from(format!("hooks-rule-delete-{i}")),
            true,
            locked,
        )
        .when(!locked, |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                this.hooks_edit_rules(cx, move |rules| {
                    if i < rules.len() {
                        rules.remove(i);
                    }
                })
            }))
        });

        let header = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(enabled_toggle)
            .child(div().relative().child(event_trigger).when(
                !locked && self.hooks.menu == Some(HooksMenu::Event(i)),
                |d| d.child(self.hooks_menu(format!("hooks-event-{i}"), event_items, cx)),
            ))
            .child(div().relative().child(provider_trigger).when(
                !locked && self.hooks.menu == Some(HooksMenu::Provider(i)),
                |d| d.child(self.hooks_menu(format!("hooks-provider-{i}"), provider_items, cx)),
            ))
            .child(div().flex_1())
            .child(delete);

        let mut col = div()
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(header);
        if matches!(event, HookEventType::QuotaLow) {
            let threshold = self.hooks_input(
                format!("hooks-threshold-{i}"),
                HooksField::Threshold(i),
                SharedString::from("90"),
                locked,
                cx,
            );
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(rgb(TEXT_2))
                            .child(self.t(K::HooksThreshold)),
                    )
                    .child(div().w(px(64.0)).child(threshold))
                    .child(div().text_size(px(12.5)).text_color(rgb(TEXT_2)).child("%")),
            );
        }
        let executable = self.hooks_input(
            format!("hooks-exec-{i}"),
            HooksField::Executable(i),
            self.t(K::HooksExecutablePlaceholder),
            locked,
            cx,
        );
        col = col.child(executable);

        let can_add_arg = !locked && can_add_argument(rule.arguments.len());
        let add_arg = Self::hooks_link(
            SharedString::from(format!("hooks-add-arg-{i}")),
            SharedString::from(format!("+ {}", self.t(K::HooksAddArgument))),
            !can_add_arg,
        )
        .when(can_add_arg, |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                this.hooks_edit_rules(cx, move |rules| {
                    if let Some(r) = rules.get_mut(i)
                        && can_add_argument(r.arguments.len())
                    {
                        r.arguments.push(String::new());
                    }
                })
            }))
        });
        let mut args = div().flex().flex_col().gap(px(6.0)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(rgb(TEXT_2))
                        .child(self.t(K::HooksArguments)),
                )
                .child(add_arg),
        );
        for j in 0..rule.arguments.len() {
            let field = self.hooks_input(
                format!("hooks-arg-{i}-{j}"),
                HooksField::Argument(i, j),
                self.t(K::HooksArgument),
                locked,
                cx,
            );
            let remove = Self::hooks_icon(
                SharedString::from(format!("hooks-arg-delete-{i}-{j}")),
                false,
                locked,
            )
            .when(!locked, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    this.hooks_edit_rules(cx, move |rules| {
                        if let Some(r) = rules.get_mut(i)
                            && j < r.arguments.len()
                        {
                            r.arguments.remove(j);
                        }
                    })
                }))
            });
            args = args.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(field)
                    .child(remove),
            );
        }
        col.child(args).into_any_element()
    }

    pub(crate) fn hooks_pane(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.hooks;
        let lang = self.lang();
        let locked = state.load_error.is_some();
        let settings_on = self.settings.hooks_enabled;
        let on = settings_on && state.file_enabled;
        let partly_on = settings_on != state.file_enabled;

        let switch = Self::hooks_switch(SharedString::from("hooks-enabled"), on, locked)
            .when(!locked, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| this.hooks_set_enabled(!on, cx)))
            });
        let mut enable_fields: Vec<AnyElement> = vec![
            Self::field(
                self.t(K::HooksEnableLabel),
                Some(self.t(K::HooksEnableSubtitle)),
                switch.into_any_element(),
            ),
            div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .py(px(8.0))
                .text_size(px(12.0))
                .line_height(px(16.8))
                .text_color(rgb(TEXT_2))
                .child(Self::hooks_warning_mark())
                .child(div().flex_1().child(self.t(K::HooksTrustWarning)))
                .into_any_element(),
        ];
        if partly_on {
            enable_fields.push(Self::hooks_key_row(self.t(K::HooksPartlyOn)).into_any_element());
        }
        let enable_group = Self::group(Some(self.t(K::TabHooks)), enable_fields, None);

        let mut rule_fields: Vec<AnyElement> = Vec::new();
        if let Some(message) = &state.load_error {
            let text = format_locale(lang, K::HooksLoadError, &[message.as_str()]);
            rule_fields.push(
                Self::hooks_key_row(SharedString::from(text))
                    .text_color(rgb(ERROR))
                    .into_any_element(),
            );
        } else if state.rules.is_empty() {
            rule_fields.push(Self::hooks_key_row(self.t(K::HooksEmpty)).into_any_element());
        }
        for (i, rule) in state.rules.iter().enumerate() {
            rule_fields.push(self.hooks_rule_row(i, rule, locked, cx));
        }
        let can_add = !locked && can_add_rule(state.rules.len());
        let add_rule = Self::hooks_link(
            SharedString::from("hooks-add-rule"),
            SharedString::from(format!("+ {}", self.t(K::HooksAddRule))),
            !can_add,
        )
        .when(can_add, |d| {
            d.on_click(cx.listener(|this, _, _, cx| {
                this.hooks_edit_rules(cx, |rules| {
                    if can_add_rule(rules.len()) {
                        rules.push(new_hook_rule());
                    }
                })
            }))
        });
        rule_fields.push(div().py(px(10.0)).child(add_rule).into_any_element());
        if let Some(message) = &state.save_error {
            let text = format_locale(lang, K::HooksSaveError, &[message.as_str()]);
            rule_fields.push(
                Self::hooks_key_row(SharedString::from(text))
                    .text_color(rgb(ERROR))
                    .into_any_element(),
            );
        }
        let footer = state.path.as_ref().map(|path| {
            let shown = path.display().to_string();
            let text = format_locale(lang, K::HooksRulesFooter, &[shown.as_str()]);
            div().child(text).into_any_element()
        });
        let rules_group = Self::group(Some(self.t(K::HooksRulesHeader)), rule_fields, footer);

        div().child(
            div()
                .id("hooks-pane")
                .track_focus(&state.focus)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.hooks_key(ev, cx)))
                .flex()
                .flex_col()
                .gap(px(20.0))
                .child(enable_group)
                .child(rules_group),
        )
    }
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
        assert!(matches!(
            rule_event(
                Some(HookEventType::QuotaLow),
                &[HookEventType::UsageUpdated]
            ),
            HookEventType::QuotaLow
        ));
        assert!(matches!(
            rule_event(None, &[HookEventType::UsageUpdated]),
            HookEventType::UsageUpdated
        ));
        assert!(matches!(rule_event(None, &[]), HookEventType::QuotaReached));
    }

    #[test]
    fn event_names_round_trip() {
        for event in HookEventType::ALL {
            assert!(
                matches!(HookEventType::parse(event.as_str()), Some(p) if p.as_str() == event.as_str())
            );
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
        let p = &ProviderId::all()[0];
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
}
