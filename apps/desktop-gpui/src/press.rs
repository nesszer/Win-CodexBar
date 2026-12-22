//! Presses from a screen reader or another UI Automation client.
//!
//! On its own, gpui turns an accessibility press into a mouse click at the
//! control's centre. A control scrolled out of view has nothing under that point,
//! so the press is lost. `on_press` runs the control's own handler instead.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AccessibleAction, AnyElement, App, ClickEvent, StatefulInteractiveElement, Window, div,
    prelude::*,
};

thread_local! {
    /// Set while building controls that something else covers.
    static COVERED: Cell<bool> = const { Cell::new(false) };
}

/// While this lives, `on_press` leaves accessibility presses to gpui's mouse
/// click, so they land on whatever covers the control, as a real click would.
#[must_use]
pub(crate) struct Covered {
    before: bool,
}

pub(crate) fn cover_if(covered: bool) -> Covered {
    Covered {
        before: COVERED.replace(covered || COVERED.get()),
    }
}

impl Drop for Covered {
    fn drop(&mut self) {
        COVERED.set(self.before);
    }
}

/// Dims the control and blocks presses on it when `disabled`.
pub(crate) fn disabled_if(disabled: bool, control: impl FnOnce() -> AnyElement) -> AnyElement {
    if !disabled {
        return control();
    }
    let _covered = cover_if(true);
    div()
        .relative()
        .flex_none()
        .opacity(0.45)
        .child(control())
        .child(div().absolute().top_0().left_0().size_full().occlude())
        .into_any_element()
}

pub(crate) trait Press: StatefulInteractiveElement + Sized {
    /// `on_click` that a screen reader can also use while the control is scrolled out of view.
    fn on_press(self, press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        if COVERED.get() {
            return self.on_click(press);
        }
        let press = Rc::new(press);
        let from_reader = press.clone();
        #[cfg(test)]
        let this = tests::record(self, press.clone());
        #[cfg(not(test))]
        let this = self;
        this.on_click(move |event, window, cx| press(event, window, cx))
            .on_a11y_action(AccessibleAction::Click, move |_, window, cx| {
                from_reader(&ClickEvent::default(), window, cx)
            })
    }
}

impl<E: StatefulInteractiveElement> Press for E {}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::Path;

    use gpui::VisualTestContext;

    use super::*;

    type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

    thread_local! {
        /// gpui has no test hook that sends an accessibility action, so tests
        /// run the handler `on_press` registered for an element id.
        static HANDLERS: RefCell<HashMap<String, Handler>> = RefCell::default();
    }

    pub(super) fn record<E: StatefulInteractiveElement>(mut element: E, press: Handler) -> E {
        if let Some(id) = &element.interactivity().element_id {
            HANDLERS.with_borrow_mut(|all| all.insert(id.to_string(), press));
        }
        element
    }

    /// Redraws, then presses the control as a screen reader would. False when
    /// the control has no handler of its own in the new frame.
    pub(crate) fn press_from_reader(cx: &mut VisualTestContext, id: &str) -> bool {
        HANDLERS.with_borrow_mut(HashMap::clear);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let Some(press) = HANDLERS.with_borrow(|all| all.get(id).cloned()) else {
            return false;
        };
        cx.update(|window, cx| press(&ClickEvent::default(), window, cx));
        cx.run_until_parked();
        true
    }

    fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("a source folder") {
            let path = entry.expect("a folder entry").path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// A plain `on_click` is only for a dialog body that swallows mouse clicks.
    #[test]
    fn controls_use_on_press() {
        let mut files = Vec::new();
        rust_files(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut files,
        );
        assert!(files.len() > 40, "found only {} source files", files.len());
        for path in files.iter().filter(|p| !p.ends_with("press.rs")) {
            let text = std::fs::read_to_string(path).expect("a readable source file");
            for (n, line) in text.lines().enumerate() {
                assert!(
                    !line.contains(".on_click(") || line.contains("cx.stop_propagation())"),
                    "{}:{}: use on_press, so screen readers can press it out of view",
                    path.display(),
                    n + 1
                );
            }
        }
    }
}
