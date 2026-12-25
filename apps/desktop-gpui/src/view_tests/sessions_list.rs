//! The Usage & Spend sessions list builds only the rows near the viewport.
//! Synthetic sessions only; no test reads real usage logs.

use gpui::{Modifiers, VisualTestContext, WindowHandle};
use serde_json::{Value, json};

use crate::settings_window::{Nav, Pane, SettingsView};

const COUNT: usize = 1_000;

/// Newest first: `conv-0000` is the first row of the default order.
fn fixture() -> Value {
    let conversations: Vec<Value> = (0..COUNT)
        .map(|i| {
            let minute = COUNT - i;
            json!({
                "id": id(i),
                "displayTitle": format!("Session {i:04}"),
                "latestActivity": format!("2026-12-01T{:02}:{:02}:00Z", minute / 60, minute % 60),
                "totals": { "totalTokens": i },
                "costEstimate": { "knownUsd": 0.5, "unknownTokens": 0 },
            })
        })
        .collect();
    json!({
        "rows": [],
        "tokenActivity": [],
        "contract": { "providerId": "codex", "daily": [], "conversations": conversations },
        "trend": {
            "startDay": "2026-01-01",
            "endDay": "2026-04-30",
            "timeZone": "UTC",
            "sources": [{ "id": "codex", "providerId": "codex", "displayName": "Codex", "knownZero": false }],
            "daily": [],
            "hourly": [],
            "hourlyDays": []
        }
    })
}

fn id(index: usize) -> String {
    format!("conv-{index:04}")
}

struct List {
    window: WindowHandle<SettingsView>,
    vcx: VisualTestContext,
}

impl List {
    fn open() -> Self {
        let (window, mut vcx) = super::focus::open_settings_on(Pane::General);
        // Navigate first (it clears `requested`), then install the data in the
        // same update so render never starts a real log load.
        window
            .update(&mut vcx, |view, _, cx| {
                let pane = Pane::UsageSpend;
                view.navigate(
                    Nav {
                        pane,
                        provider: None,
                    },
                    cx,
                );
                view.set_spend_summary_for_test(fixture(), cx);
                view.show_sessions_for_test("", cx);
            })
            .expect("settings window should stay open");
        let mut list = Self { window, vcx };
        list.draw();
        list
    }

    /// Two draws: the first finds the list, the second builds what it shows.
    fn draw(&mut self) {
        for _ in 0..2 {
            self.vcx.update(|window, _| window.refresh());
            self.vcx.run_until_parked();
        }
    }

    fn view<T>(&mut self, read: impl FnOnce(&mut SettingsView, &gpui::Window) -> T) -> T {
        self.window
            .update(&mut self.vcx, |view, window, _| read(view, window))
            .expect("settings window should stay open")
    }

    fn built(&mut self, index: usize) -> bool {
        self.view(|view, _| view.built_sessions_for_test().contains(&id(index)))
    }

    fn scroll(&mut self, fraction: f32) {
        self.view(|view, _| view.scroll_page_for_test(fraction));
        self.draw();
    }

    fn focused(&mut self) -> Option<String> {
        self.view(|view, window| view.focused_session_for_test(window))
    }

    fn press(&mut self, key: &str) {
        self.vcx.simulate_keystrokes(key);
        self.vcx.run_until_parked();
    }

    fn press_until_a_row_has_focus(&mut self, key: &str) -> String {
        for _ in 0..200 {
            self.press(key);
            if let Some(id) = self.focused() {
                return id;
            }
        }
        panic!("{key} never reached a session row");
    }
}

#[test]
fn every_row_on_screen_is_built_at_any_height_and_scroll_position() {
    let _lock = super::save_lock();
    let mut list = List::open();
    for height in [300.0, 700.0, 2_000.0] {
        list.vcx
            .simulate_resize(gpui::size(gpui::px(900.0), gpui::px(height)));
        for step in 0..=20 {
            list.scroll(step as f32 / 20.0);
            let (shown, built) = list.view(|view, _| {
                (
                    view.sessions_on_screen_for_test(COUNT),
                    view.built_sessions_for_test(),
                )
            });
            assert!(
                !(5..=15).contains(&step) || !shown.is_empty(),
                "no rows at step {step}"
            );
            for position in shown {
                assert!(
                    built.contains(&id(position)),
                    "row {position} is blank at height {height}, step {step}"
                );
            }
        }
    }
}

#[test]
fn a_long_list_builds_few_rows_at_the_same_page_height() {
    let _lock = super::save_lock();
    let mut list = List::open();
    for fraction in [0.0, 0.5, 1.0] {
        list.scroll(fraction);
        let count = list.view(|view, _| view.built_sessions_for_test().len());
        assert!(
            (1..100).contains(&count),
            "{count} rows built at {fraction}"
        );
    }
    assert!(list.built(COUNT - 1) && list.built(COUNT - 5) && !list.built(COUNT / 2));

    let height = list.view(|view, _| view.page_height_for_test());
    // A screen reader gets every row, so this measures the full list.
    list.vcx.simulate_accessibility_activation();
    list.draw();
    assert_eq!(
        list.view(|view, _| view.built_sessions_for_test().len()),
        COUNT
    );
    assert_eq!(list.view(|view, _| view.page_height_for_test()), height);
}

#[test]
fn a_row_clicks_after_scrolling_and_search_shrinks_the_list() {
    let _lock = super::save_lock();
    let mut list = List::open();
    list.scroll(1.0);
    let point = list.view(|view, _| view.session_row_point_for_test(COUNT - 3));
    list.vcx.simulate_click(point, Modifiers::default());
    assert_eq!(
        list.view(|view, _| view.selected_session_for_test()),
        Some(id(COUNT - 3))
    );

    list.window
        .update(&mut list.vcx, |view, _, cx| {
            view.show_sessions_for_test("session 07", cx)
        })
        .expect("settings window should stay open");
    list.scroll(0.0);
    assert!(list.built(700) && list.built(799) && !list.built(0) && !list.built(800));
}

#[test]
fn tab_walks_every_row_past_the_built_edge() {
    let _lock = super::save_lock();
    let mut list = List::open();
    assert_eq!(list.press_until_a_row_has_focus("tab"), id(0));
    for index in 1..80 {
        list.press("tab");
        assert_eq!(list.focused(), Some(id(index)));
    }
    list.scroll(1.0);
    assert_eq!(
        list.focused(),
        Some(id(79)),
        "scrolling away keeps the focus"
    );
    list.press("shift-tab");
    assert_eq!(list.focused(), Some(id(78)));
}

#[test]
fn shift_tab_enters_the_list_at_the_last_row() {
    let _lock = super::save_lock();
    let mut list = List::open();
    assert_eq!(list.press_until_a_row_has_focus("shift-tab"), id(COUNT - 1));
    list.press("shift-tab");
    assert_eq!(list.focused(), Some(id(COUNT - 2)));
}
