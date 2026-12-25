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
                "costEstimate": { "knownUsd": cost_of(i) as f64, "unknownTokens": 0 },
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

/// Cost in dollars for row `index`. Multiplying by 7 is a bijection modulo COUNT, so every
/// row has its own cost except rows 0 and COUNT - 1, which both cost 0 and tie.
fn cost_of(index: usize) -> usize {
    if index == COUNT - 1 {
        0
    } else {
        (index * 7) % COUNT
    }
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

fn truncated(count: usize) -> Value {
    let mut summary = fixture();
    summary["contract"]["conversations"]
        .as_array_mut()
        .expect("the fixture has conversations")
        .truncate(count);
    summary
}

fn without(index: usize) -> Value {
    let mut summary = fixture();
    summary["contract"]["conversations"]
        .as_array_mut()
        .expect("the fixture has conversations")
        .retain(|session| session["id"].as_str() != Some(id(index).as_str()));
    summary
}

fn ids(indexes: impl Iterator<Item = usize>) -> Vec<String> {
    indexes.map(id).collect()
}

fn aria_labels(json: &str) -> Vec<String> {
    let tree: Value = serde_json::from_str(json).expect("the accessibility tree is JSON");
    tree["nodes"]
        .as_object()
        .into_iter()
        .flat_map(|nodes| nodes.values())
        .filter_map(|node| node["aria"]["label"].as_str().map(str::to_string))
        .collect()
}

impl List {
    fn install(&mut self, summary: Value) {
        self.window
            .update(&mut self.vcx, |view, _, cx| {
                view.set_spend_summary_for_test(summary, cx)
            })
            .expect("settings window should stay open");
    }

    fn set_query(&mut self, query: &str) {
        self.window
            .update(&mut self.vcx, |view, _, cx| {
                view.show_sessions_for_test(query, cx)
            })
            .expect("settings window should stay open");
    }

    fn set_sort(&mut self, sort: &str, ascending: bool) {
        self.window
            .update(&mut self.vcx, |view, _, cx| {
                view.set_sessions_sort_for_test(sort, ascending, cx)
            })
            .expect("settings window should stay open");
    }

    fn click_position(&mut self, position: usize) {
        let point = self.view(|view, _| view.session_row_point_for_test(position));
        self.vcx.simulate_click(point, Modifiers::default());
    }

    /// Draws until the built rows stop changing, then checks that every row on screen is built.
    fn settle(&mut self, expected: &[String]) {
        let mut before = self.view(|view, _| view.built_sessions_for_test());
        for _ in 0..6 {
            self.draw();
            let after = self.view(|view, _| view.built_sessions_for_test());
            let stable = after == before;
            before = after;
            if stable {
                break;
            }
        }
        let (shown, built) = self.view(|view, _| {
            (
                view.sessions_on_screen_for_test(expected.len()),
                view.built_sessions_for_test(),
            )
        });
        assert!(
            expected.is_empty() || !shown.is_empty(),
            "no rows are on screen for {} expected rows",
            expected.len()
        );
        for position in shown {
            assert!(
                built.contains(&expected[position]),
                "row {position} is blank after settling"
            );
        }
    }
}

#[test]
fn draws_settle_after_each_change_to_the_list() {
    let _lock = super::save_lock();
    let mut list = List::open();
    let all = ids(0..COUNT);
    list.settle(&all);
    list.scroll(1.0);
    list.settle(&all);
    list.scroll(0.0);
    // 300 px tall leaves no room below the header, so no row is on screen there.
    // 360 px shows the first two rows and keeps the non-empty check meaningful.
    list.vcx
        .simulate_resize(gpui::size(gpui::px(900.0), gpui::px(360.0)));
    list.settle(&all);
    list.vcx
        .simulate_resize(gpui::size(gpui::px(900.0), gpui::px(2_000.0)));
    list.settle(&all);
    list.set_query("nothing");
    list.settle(&[]);
    list.set_query("");
    list.settle(&all);
    list.scroll(1.0);
    list.install(truncated(100));
    list.settle(&ids(0..100));
    list.install(fixture());
    list.scroll(0.0);
    list.settle(&all);
    list.click_position(0);
    assert_eq!(
        list.view(|view, _| view.selected_session_for_test()),
        Some(id(0))
    );
    list.settle(&all);
}

#[test]
fn rows_keep_their_place_when_a_detail_opens_and_after_scrolling() {
    let _lock = super::save_lock();
    let mut list = List::open();
    list.scroll(0.5);
    list.click_position(500);
    assert_eq!(
        list.view(|view, _| view.selected_session_for_test()),
        Some(id(500))
    );
    list.click_position(501);
    assert_eq!(
        list.view(|view, _| view.selected_session_for_test()),
        Some(id(501))
    );
    list.scroll(1.0);
    list.click_position(COUNT - 2);
    assert_eq!(
        list.view(|view, _| view.selected_session_for_test()),
        Some(id(COUNT - 2))
    );
}

#[test]
fn keys_for_the_list_keep_focus_on_a_built_row() {
    let _lock = super::save_lock();
    let mut list = List::open();
    assert_eq!(list.press_until_a_row_has_focus("tab"), id(0));
    for key in ["pagedown", "end", "pageup", "home"] {
        list.press(key);
        let focused = list.focused().expect("a row keeps focus");
        let built = list.view(|view, _| view.built_sessions_for_test());
        assert!(
            built.contains(&focused),
            "{key} left an unbuilt row focused"
        );
    }
}

#[test]
fn focus_survives_scrolling_the_focused_row_out_of_view() {
    let _lock = super::save_lock();
    let mut list = List::open();
    assert_eq!(list.press_until_a_row_has_focus("tab"), id(0));
    list.scroll(1.0);
    assert_eq!(
        list.focused(),
        Some(id(0)),
        "scrolling dropped the focused row"
    );
}

#[test]
fn focus_survives_scrolling_a_later_row_out_of_view() {
    let _lock = super::save_lock();
    let mut list = List::open();
    assert_eq!(list.press_until_a_row_has_focus("tab"), id(0));
    for _ in 1..=25 {
        list.press("tab");
    }
    assert_eq!(list.focused(), Some(id(25)));
    list.scroll(1.0);
    assert_eq!(
        list.focused(),
        Some(id(25)),
        "scrolling dropped the focused row"
    );
}

#[test]
fn focus_survives_a_refresh_and_a_new_sort() {
    let _lock = super::save_lock();
    let mut list = List::open();
    assert_eq!(list.press_until_a_row_has_focus("tab"), id(0));
    for _ in 1..=5 {
        list.press("tab");
    }
    assert_eq!(list.focused(), Some(id(5)));
    list.install(fixture());
    list.settle(&ids(0..COUNT));
    assert_eq!(list.focused(), Some(id(5)), "a refresh moved focus");
    list.set_sort("tokens", false);
    list.settle(&ids((0..COUNT).rev()));
    assert_eq!(list.focused(), Some(id(5)), "a new sort moved focus");
}

/// Pins the removed-row behaviour: a removed focused row releases focus and
/// is not built, the same as a row whose element stops rendering. Tab does
/// not recover focus here (suspected: dispatch with no focus starts at the
/// root, not at the panel's `focus_nav`); that is a known gap, not a fix.
#[test]
fn focus_releases_when_its_row_is_removed() {
    let _lock = super::save_lock();
    let mut list = List::open();
    assert_eq!(list.press_until_a_row_has_focus("tab"), id(0));
    for _ in 1..=5 {
        list.press("tab");
    }
    assert_eq!(list.focused(), Some(id(5)));
    list.install(without(5));
    assert_eq!(list.focused(), None);
    assert!(!list.built(5));
}

#[test]
fn every_sort_direction_and_search_shows_the_same_rows_in_order() {
    let _lock = super::save_lock();
    let mut list = List::open();
    let queries: [(&str, Vec<usize>); 4] = [
        ("", (0..COUNT).collect()),
        ("session 07", (700..800).collect()),
        ("CONV-01", (100..200).collect()),
        ("nothing", Vec::new()),
    ];
    // (sort, ascending, reversed): Activity is newest first when descending (conv-0000 is
    // newest) and Tokens is highest first when descending. Cost order comes from `cost_of`.
    let sorts = [
        ("activity", false, false),
        ("activity", true, true),
        ("tokens", false, true),
        ("tokens", true, false),
        ("cost", false, false),
        ("cost", true, false),
    ];
    for (query, matched) in queries {
        list.set_query(query);
        for (sort, ascending, reversed) in sorts {
            list.set_sort(sort, ascending);
            let mut order = matched.clone();
            match sort {
                // Costs are unique except rows 0 and COUNT - 1. A tie keeps index order,
                // which is activity newest first.
                "cost" => order.sort_by_key(|&index| {
                    let cost = if ascending {
                        cost_of(index)
                    } else {
                        COUNT - cost_of(index)
                    };
                    (cost, index)
                }),
                _ if reversed => order.reverse(),
                _ => {}
            }
            let expected = ids(order.into_iter());
            for fraction in [0.0, 1.0] {
                list.scroll(fraction);
                list.settle(&expected);
                let shown = list.view(|view, _| view.sessions_clickable_for_test(expected.len()));
                assert_eq!(
                    shown.is_empty(),
                    expected.is_empty(),
                    "{sort} asc={ascending} query={query:?} at fraction {fraction}"
                );
                if let (Some(&first), Some(&last)) = (shown.first(), shown.last()) {
                    for position in [first, last] {
                        list.click_position(position);
                        assert_eq!(
                            list.view(|view, _| view.selected_session_for_test()),
                            Some(expected[position].clone()),
                            "{sort} asc={ascending} query={query:?} at position {position}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn every_row_and_the_search_box_have_a_screen_reader_label() {
    let _lock = super::save_lock();
    let mut list = List::open();
    let json = super::a11y::tree_json(&mut list.vcx);
    assert!(
        super::a11y::unlabeled_controls(&json).is_empty(),
        "a named control has no label"
    );
    let labels = aria_labels(&json);
    let shown = list.view(|view, _| view.sessions_on_screen_for_test(COUNT));
    assert!(!shown.is_empty(), "no rows are on screen");
    for position in shown {
        let label = format!("Session {position:04}");
        assert!(labels.contains(&label), "row {position} has no label");
    }
}
