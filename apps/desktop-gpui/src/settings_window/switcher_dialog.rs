//! Switcher dialog (the Settings switcher sheet).
//!
//! Ported: the Tab focus trap, now a cycle. Tab and Shift+Tab move through Record and
//! Clear (per row), then Restore, then Done, wrapping at both ends. Tab from the dialog
//! itself goes to the first Record; Shift+Tab goes to Done. Enter or Space runs the
//! focused control. The stale error line and recording state are cleared when the sheet
//! closes (switcher_reset), so a reopen after Escape starts clean.
//!
//! Not ported: the root Escape branch in settings_window.rs (not owned here) sets
//! switcher_sheet = false without calling close_switcher, so it must also call
//! switcher_reset().

use std::collections::BTreeMap;

use codexbar::switcher_shortcuts::{self, SwitcherShortcutError};

use super::*;

const RECORD_IDS: [&str; 11] = [
    "sw-rec-0",
    "sw-rec-1",
    "sw-rec-2",
    "sw-rec-3",
    "sw-rec-4",
    "sw-rec-5",
    "sw-rec-6",
    "sw-rec-7",
    "sw-rec-8",
    "sw-rec-9",
    "sw-rec-10",
];
const CLEAR_IDS: [&str; 11] = [
    "sw-clr-0",
    "sw-clr-1",
    "sw-clr-2",
    "sw-clr-3",
    "sw-clr-4",
    "sw-clr-5",
    "sw-clr-6",
    "sw-clr-7",
    "sw-clr-8",
    "sw-clr-9",
    "sw-clr-10",
];

/// Dialog state, kept in `AboutState` (settings_window.rs has no field for it).
pub(crate) struct SwitcherState {
    /// Action whose shortcut is being recorded.
    pub(crate) recording: Option<&'static str>,
    /// Last rejected change: the action and why it was rejected.
    pub(crate) error: Option<(&'static str, SwitcherShortcutError)>,
    /// Focused while recording, so key presses reach the dialog.
    pub(crate) focus: FocusHandle,
    /// Tab order: Record and Clear per row, then Restore, then Done.
    pub(crate) order: Vec<FocusHandle>,
}

impl SwitcherState {
    pub(crate) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self {
            recording: None,
            error: None,
            focus: cx.focus_handle(),
            order: (0..2 * switcher_shortcuts::DEFAULTS.len() + 2)
                .map(|_| cx.focus_handle())
                .collect(),
        }
    }
}

/// Builds a shortcut string such as "ctrl+alt+left" from one key press.
/// Returns None for keys that cannot be a shortcut (modifier-only presses,
/// punctuation other than ",", and so on).
pub(crate) fn shortcut_from_parts(key: &str, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    let key = key.to_ascii_lowercase();
    let key_ok = matches!(key.as_str(), "left" | "right" | ",")
        || (key.len() == 1 && key.chars().all(|c| c.is_ascii_alphanumeric()));
    if !key_ok {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    if ctrl {
        parts.push("ctrl");
    }
    if alt {
        parts.push("alt");
    }
    if shift {
        parts.push("shift");
    }
    parts.push(&key);
    Some(parts.join("+"))
}

/// Applies one new shortcut to the saved overrides and returns the map to save,
/// or the validation error (duplicate or reserved shortcut, bad text).
pub(crate) fn assign_overrides(
    current: &BTreeMap<String, String>,
    action: &str,
    shortcut: &str,
) -> Result<BTreeMap<String, String>, SwitcherShortcutError> {
    let shortcut = switcher_shortcuts::normalize(shortcut)?;
    let mut effective = switcher_shortcuts::resolve_or_default(current);
    effective.insert(action.to_string(), shortcut);
    switcher_shortcuts::resolve(&effective)?;
    switcher_shortcuts::normalize_overrides(&effective)
}

/// "ctrl+alt+1" -> "Ctrl+Alt+1".
pub(crate) fn display_shortcut(shortcut: &str) -> String {
    shortcut
        .split('+')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn error_key(err: &SwitcherShortcutError) -> K {
    match err {
        SwitcherShortcutError::UnknownAction(_) => K::SwitcherShortcutErrorUnknown,
        SwitcherShortcutError::Duplicate => K::SwitcherShortcutErrorDuplicate,
        SwitcherShortcutError::Reserved(_) => K::SwitcherShortcutErrorReserved,
        SwitcherShortcutError::Invalid(_) => K::SwitcherShortcutErrorInvalid,
    }
}

impl SettingsView {
    fn action_label(&self, action: &str) -> SharedString {
        match action {
            "previous" => self.t(K::SwitcherShortcutPrevious),
            "next" => self.t(K::SwitcherShortcutNext),
            other => format!(
                "{} {}",
                self.t(K::SwitcherShortcutSelect),
                &other["select".len()..]
            )
            .into(),
        }
    }

    pub(crate) fn sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        let st = &self.about.switcher;
        let n = switcher_shortcuts::DEFAULTS.len();
        let effective = switcher_shortcuts::resolve_or_default(&self.settings.switcher_shortcuts);

        let mut rows = Vec::new();
        for (i, &(action, _)) in switcher_shortcuts::DEFAULTS.iter().enumerate() {
            let value = effective
                .get(action)
                .map(String::as_str)
                .unwrap_or(switcher_shortcuts::NONE);
            let shown: SharedString = if value == switcher_shortcuts::NONE {
                self.t(K::SwitcherShortcutNone)
            } else {
                display_shortcut(value).into()
            };
            let recording = st.recording == Some(action);
            let record_label = if recording {
                self.t(K::ShortcutRecordingLabel)
            } else {
                self.t(K::ShortcutRecordButton)
            };
            let record = div()
                .id(("sw-focus-rec", i))
                .track_focus(&st.order[2 * i])
                .child(Self::button(RECORD_IDS[i], record_label, false).on_press(
                    cx.listener(move |this, _, window, cx| this.switcher_start(action, window, cx)),
                ));
            let clear = div()
                .id(("sw-focus-clr", i))
                .track_focus(&st.order[2 * i + 1])
                .child(
                    Self::button(CLEAR_IDS[i], self.t(K::ShortcutClearButton), false).on_press(
                        cx.listener(move |this, _, _, cx| {
                            this.switcher_assign(action, switcher_shortcuts::NONE, cx)
                        }),
                    ),
                );
            let control = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(crate::theme::current().text_2))
                        .child(shown),
                )
                .child(record)
                .child(clear)
                .into_any_element();
            rows.push(Self::field(self.action_label(action), None, control));
        }

        let mut footer = Vec::new();
        if st.recording.is_some() {
            footer.push(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::SwitcherShortcutRecordingHint))
                    .into_any_element(),
            );
        }
        if let Some((action, err)) = &st.error {
            let msg = format!("{}: {}", self.action_label(action), self.t(error_key(err)));
            footer.push(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().error_row))
                    .child(msg)
                    .into_any_element(),
            );
        }

        let list = div()
            .id("switcher-rows")
            .max_h(px(360.0))
            .overflow_y_scroll()
            .child(Self::group(None, rows, None));

        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(8.0))
            .child(
                div()
                    .id("sw-focus-restore")
                    .track_focus(&st.order[2 * n])
                    .child(
                        Self::button("switcher-restore", self.t(K::SwitcherShortcutReset), false)
                            .on_press(cx.listener(|this, _, _, cx| this.switcher_restore(cx))),
                    ),
            )
            .child(
                div()
                    .id("sw-focus-done")
                    .track_focus(&st.order[2 * n + 1])
                    .child(
                        Self::button("switcher-done", self.t(K::DialogDone), true)
                            .on_press(cx.listener(|this, _, _, cx| this.close_switcher(cx))),
                    ),
            );

        let dialog =
            div()
                .id("switcher-dialog")
                .role(Role::Dialog)
                .aria_label(self.t(K::SwitcherShortcutsTitle))
                .track_focus(&st.focus)
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                    this.switcher_key(ev, window, cx)
                }))
                .w(px(420.0))
                .bg(rgb(crate::theme::current().menu_bg))
                .border_1()
                .border_color(white(0.12))
                .rounded(px(10.0))
                .p(px(16.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight(650.0))
                        .child(self.t(K::SwitcherShortcutsTitle)),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(crate::theme::current().text_2))
                        .child(self.t(K::SwitcherShortcutsHelper)),
                )
                .child(list)
                .children(footer)
                .child(buttons);

        div()
            .id("switcher-sheet")
            .role(Role::Button)
            .aria_label(self.t(K::ActionClose))
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(0x00000080))
            .flex()
            .items_center()
            .justify_center()
            .on_press(cx.listener(|this, _, _, cx| this.close_switcher(cx)))
            .child(dialog)
            .into_any_element()
    }

    fn switcher_start(
        &mut self,
        action: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.about.switcher.recording = Some(action);
        self.about.switcher.error = None;
        window.focus(&self.about.switcher.focus, cx);
        cx.notify();
    }

    /// Runs the control at `index` in the Tab order (see SwitcherState::order).
    fn switcher_activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let rows = switcher_shortcuts::DEFAULTS.len();
        if index == 2 * rows {
            self.switcher_restore(cx);
        } else if index > 2 * rows {
            self.close_switcher(cx);
        } else {
            let action = switcher_shortcuts::DEFAULTS[index / 2].0;
            if index.is_multiple_of(2) {
                self.switcher_start(action, window, cx);
            } else {
                self.switcher_assign(action, switcher_shortcuts::NONE, cx);
            }
        }
    }

    fn switcher_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self
            .about
            .switcher
            .order
            .iter()
            .position(|h| h.is_focused(window));
        if ev.keystroke.key == "tab" {
            cx.stop_propagation();
            let back = ev.keystroke.modifiers.shift;
            let len = self.about.switcher.order.len();
            let next = next_focus_index(focused, len, back);
            let handle = self.about.switcher.order[next].clone();
            window.focus(&handle, cx);
            return;
        }
        if self.about.switcher.recording.is_none()
            && matches!(ev.keystroke.key.as_str(), "enter" | "space")
        {
            if let Some(index) = focused {
                cx.stop_propagation();
                self.switcher_activate(index, window, cx);
            }
            return;
        }
        let Some(action) = self.about.switcher.recording else {
            return;
        };
        cx.stop_propagation();
        let k = &ev.keystroke;
        match k.key.as_str() {
            "escape" => {
                self.about.switcher.recording = None;
                cx.notify();
            }
            "backspace" if !(k.modifiers.control || k.modifiers.alt || k.modifiers.platform) => {
                self.switcher_assign(action, switcher_shortcuts::NONE, cx);
            }
            _ => {
                if let Some(shortcut) = shortcut_from_parts(
                    &k.key,
                    k.modifiers.control,
                    k.modifiers.alt,
                    k.modifiers.shift,
                ) {
                    self.switcher_assign(action, &shortcut, cx);
                }
            }
        }
    }

    fn switcher_assign(&mut self, action: &'static str, shortcut: &str, cx: &mut Context<Self>) {
        self.about.switcher.recording = None;
        match assign_overrides(&self.settings.switcher_shortcuts, action, shortcut) {
            Ok(next) => {
                self.about.switcher.error = None;
                self.update(cx, move |s| s.switcher_shortcuts = next);
            }
            Err(err) => {
                self.about.switcher.error = Some((action, err));
                cx.notify();
            }
        }
    }

    fn switcher_restore(&mut self, cx: &mut Context<Self>) {
        self.about.switcher.recording = None;
        self.about.switcher.error = None;
        self.update(cx, |s| s.switcher_shortcuts = BTreeMap::new());
    }

    /// Clears the recording state and the error line (also on Escape and navigation).
    pub(crate) fn switcher_reset(&mut self) {
        self.about.switcher.recording = None;
        self.about.switcher.error = None;
    }

    fn close_switcher(&mut self, cx: &mut Context<Self>) {
        self.switcher_sheet = false;
        self.about.switcher.recording = None;
        self.about.switcher.error = None;
        self.switcher_reset();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{assign_overrides, display_shortcut, shortcut_from_parts};
    use codexbar::switcher_shortcuts::SwitcherShortcutError;
    use std::collections::BTreeMap;

    #[test]
    fn shortcut_from_parts_orders_modifiers_and_rejects_bare_modifiers() {
        assert_eq!(
            shortcut_from_parts("1", true, false, false).as_deref(),
            Some("ctrl+1")
        );
        assert_eq!(
            shortcut_from_parts("left", false, true, false).as_deref(),
            Some("alt+left")
        );
        assert_eq!(
            shortcut_from_parts("D", true, true, true).as_deref(),
            Some("ctrl+alt+shift+d")
        );
        assert_eq!(shortcut_from_parts("shift", false, false, true), None);
        assert_eq!(shortcut_from_parts("escape", true, false, false), None);
    }

    #[test]
    fn assign_rejects_duplicate_and_reserved_shortcuts() {
        let empty = BTreeMap::new();
        // ctrl+1 is the default for select1.
        assert!(matches!(
            assign_overrides(&empty, "next", "ctrl+1"),
            Err(SwitcherShortcutError::Duplicate)
        ));
        assert!(matches!(
            assign_overrides(&empty, "previous", "ctrl+r"),
            Err(SwitcherShortcutError::Reserved(_))
        ));
    }

    #[test]
    fn assign_accepts_none_and_a_free_shortcut() {
        let empty = BTreeMap::new();
        let none = assign_overrides(&empty, "previous", "none").ok().unwrap();
        assert_eq!(none.get("previous").map(String::as_str), Some("none"));
        let alt = assign_overrides(&empty, "previous", "alt+left")
            .ok()
            .unwrap();
        assert_eq!(alt.get("previous").map(String::as_str), Some("alt+left"));
    }

    #[test]
    fn display_capitalizes_each_part() {
        assert_eq!(display_shortcut("ctrl+1"), "Ctrl+1");
        assert_eq!(display_shortcut("ctrl+alt+left"), "Ctrl+Alt+Left");
    }
}

/// Index of the control that Tab (or Shift+Tab when back is true) moves to, wrapping at both
/// ends. None means focus is on the dialog itself: Tab goes to the first control and
/// Shift+Tab to the last.
fn next_focus_index(current: Option<usize>, len: usize, back: bool) -> usize {
    if len == 0 {
        return 0;
    }
    match (current, back) {
        (None, false) => 0,
        (None, true) => len - 1,
        (Some(i), false) => (i + 1) % len,
        (Some(i), true) => (i + len - 1) % len,
    }
}

#[cfg(test)]
mod focus_order_tests {
    use super::next_focus_index;

    #[test]
    fn tab_order_wraps_at_both_ends() {
        assert_eq!(next_focus_index(None, 4, false), 0);
        assert_eq!(next_focus_index(None, 4, true), 3);
        assert_eq!(next_focus_index(Some(0), 4, false), 1);
        assert_eq!(next_focus_index(Some(3), 4, false), 0);
        assert_eq!(next_focus_index(Some(0), 4, true), 3);
        assert_eq!(next_focus_index(Some(2), 4, true), 1);
        assert_eq!(next_focus_index(Some(0), 0, false), 0);
    }
}
