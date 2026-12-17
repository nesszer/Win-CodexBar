#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::{
    App, Bounds, Context, SharedString, Window, WindowBounds, WindowOptions, div, prelude::*, px,
    rgb, size,
};
use gpui_platform::application;

struct Panel {
    title: SharedString,
}

impl Render for Panel {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(0x1e1f22))
            .text_color(rgb(0xe6e6e6))
            .child(div().text_xl().child(self.title.clone()))
            .child(bar("Codex", 0.42))
            .child(bar("Claude", 0.77))
    }
}

fn bar(name: &'static str, used: f32) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(format!("{name}  {:.0}% used", used * 100.0))
        .child(
            div()
                .h(px(8.0))
                .w_full()
                .rounded_md()
                .bg(rgb(0x3a3b3f))
                .child(div().h_full().w(gpui::relative(used)).rounded_md().bg(rgb(0x4f9dff))),
        )
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(360.0), px(240.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|_| Panel { title: "CodexBar (GPUI spike)".into() }),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
