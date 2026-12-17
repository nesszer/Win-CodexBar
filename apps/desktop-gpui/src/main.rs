//! Spike: the CodexBar tray panel drawn with GPUI instead of Tauri + WebView2.
//! Reads the same CODEXBAR_SEED_USAGE_JSON file as the Tauri proof harness so
//! the eval compares both shells on identical data.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{
    App, Bounds, Context, SharedString, Window, WindowBounds, WindowOptions, div, prelude::*, px,
    relative, rgb, size,
};
use gpui_platform::application;
use serde_json::Value;

struct Meter {
    label: SharedString,
    used: f32,
    detail: SharedString,
}

struct Card {
    name: SharedString,
    meters: Vec<Meter>,
}

struct Panel {
    cards: Vec<Card>,
    refreshes: u32,
}

fn load_cards() -> Vec<Card> {
    let Some(path) = std::env::var_os("CODEXBAR_SEED_USAGE_JSON") else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return Vec::new();
    };
    let snapshots = match value {
        Value::Array(items) => items,
        other => vec![other],
    };
    snapshots.iter().map(card_from_snapshot).collect()
}

fn card_from_snapshot(s: &Value) -> Card {
    let text = |v: &Value, k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let meters = [
        ("primary", "primaryLabel"),
        ("secondary", "secondaryLabel"),
        ("modelSpecific", "tertiaryLabel"),
    ]
    .into_iter()
    .filter_map(|(key, label_key)| {
        let w = s.get(key)?;
        let used = w.get("usedPercent").and_then(Value::as_f64)? as f32 / 100.0;
        let label = s.get(label_key).and_then(Value::as_str).unwrap_or(key);
        Some(Meter {
            label: label.to_owned().into(),
            used: used.clamp(0.0, 1.0),
            detail: text(w, "resetDescription").into(),
        })
    })
    .collect();
    Card {
        name: text(s, "displayName").into(),
        meters,
    }
}

impl Render for Panel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(0x1e1f22))
            .text_color(rgb(0xe6e6e6))
            .text_sm()
            .child(
                div()
                    .id("refresh")
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(if self.refreshes % 2 == 0 {
                        rgb(0x3a3b3f)
                    } else {
                        rgb(0x2f6f3a)
                    })
                    .hover(|s| s.bg(rgb(0x4a4b50)))
                    .child(format!("Refresh ({})", self.refreshes))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.refreshes += 1;
                        cx.notify();
                    })),
            )
            .children(self.cards.iter().map(card))
    }
}

fn card(c: &Card) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_lg()
        .bg(rgb(0x2a2b2f))
        .child(div().text_base().child(c.name.clone()))
        .children(c.meters.iter().map(meter))
}

fn meter(m: &Meter) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .justify_between()
                .child(m.label.clone())
                .child(format!("{:.0}% used", m.used * 100.0)),
        )
        .child(
            div()
                .h(px(6.0))
                .w_full()
                .rounded_md()
                .bg(rgb(0x3a3b3f))
                .child(
                    div()
                        .h_full()
                        .w(relative(m.used))
                        .rounded_md()
                        .bg(rgb(0x4f9dff)),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(0x9a9a9a))
                .child(m.detail.clone()),
        )
}

fn main() {
    let cards = load_cards();
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(360.0), px(420.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Panel {
                    cards,
                    refreshes: 0,
                })
            },
        )
        .detach_and_log_err(cx);
    });
}
