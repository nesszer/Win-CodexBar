//! The flyout's one-time "Send error reports?" card, like Tauri's
//! `ErrorReportingPrompt.tsx`. It shows only in builds with a DSN, while
//! reporting is off and the question has not been answered.

use codexbar::locale::{LocaleKey, current_language, get_text};
use codexbar::settings::{Language, Settings};
use gpui::{
    App, Context, Div, FontWeight, Pixels, Role, SharedString, Size, Stateful, TextRun, Window,
    WindowTextSystem, div, font, prelude::*, px, size as size_of, transparent_black,
};

use crate::press::Press;
use crate::{FONT, KeyboardFocus, PANEL_W, Panel, theme::Palette};

const MARGIN_X: f32 = 14.0;
const MARGIN_BOTTOM: f32 = 10.0;
const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 10.0;
const GAP: f32 = 8.0;
const TEXT_SIZE: f32 = 13.0;
const TITLE_LINE: f32 = 17.0;
const BODY_LINE: f32 = 18.0;
const ACTION_GAP: f32 = 6.0;
const ACTION_PAD_X: f32 = 10.0;
const ACTION_PAD_Y: f32 = 5.0;
const ACTION_BORDER: f32 = 1.0;
const ACTION_TEXT: f32 = 12.5;
const ACTION_LINE: f32 = 16.0;
/// The panel has a 1 px inset on each side.
const TEXT_W: f32 = PANEL_W - 2.0 - 2.0 * (MARGIN_X + PAD_X);
const ACTION_W: f32 = (TEXT_W - ACTION_GAP) / 2.0;

#[cfg(test)]
thread_local! {
    /// Stands in for the build's DSN in tests.
    pub(crate) static TEST_DSN: std::cell::Cell<Option<&'static str>> =
        const { std::cell::Cell::new(None) };
}

fn build_dsn() -> Option<&'static str> {
    #[cfg(test)]
    return TEST_DSN.get();
    #[cfg(not(test))]
    option_env!("CODEXBAR_SENTRY_DSN")
}

/// Whether the flyout still has to ask.
pub(crate) fn should_ask(settings: &Settings) -> bool {
    let answered = settings.error_reporting_enabled || settings.error_reporting_prompted;
    !answered && build_dsn().is_some_and(|dsn| !dsn.trim().is_empty())
}

fn words(lang: Language, key: LocaleKey) -> SharedString {
    get_text(lang, key).into()
}

/// Height of `text` wrapped to `width`, shaped the way the card draws it.
pub(crate) fn text_height(
    cx: &App,
    text: SharedString,
    size: f32,
    weight: FontWeight,
    line: f32,
    width: f32,
) -> f32 {
    f32::from(text_size(cx, text, size, weight, line, Some(width)).height)
}

/// Size of `text`, wrapped to `width` when there is one.
pub(crate) fn text_size(
    cx: &App,
    text: SharedString,
    size: f32,
    weight: FontWeight,
    line: f32,
    width: Option<f32>,
) -> Size<Pixels> {
    let mut font = font(FONT);
    font.weight = weight;
    let run = TextRun {
        len: text.len(),
        font,
        color: transparent_black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    WindowTextSystem::new(cx.text_system().clone())
        .shape_text(text, px(size), &[run], width.map(px), None)
        .map_or(size_of(px(0.0), px(line)), |lines| {
            lines.iter().fold(Size::default(), |all, l| {
                let l = l.size(px(line));
                size_of(all.width.max(l.width), all.height + l.height)
            })
        })
}

/// The card's height with its bottom margin.
pub(crate) fn height(cx: &App) -> f32 {
    let lang = current_language();
    let title = text_height(
        cx,
        words(lang, LocaleKey::ErrorReportingPromptTitle),
        TEXT_SIZE,
        FontWeight::SEMIBOLD,
        TITLE_LINE,
        TEXT_W,
    );
    let body = text_height(
        cx,
        words(lang, LocaleKey::ErrorReportingHelper),
        TEXT_SIZE,
        FontWeight::NORMAL,
        BODY_LINE,
        TEXT_W,
    );
    let action = [
        LocaleKey::ErrorReportingPromptAccept,
        LocaleKey::ErrorReportingPromptDecline,
    ]
    .into_iter()
    .map(|key| {
        text_height(
            cx,
            words(lang, key),
            ACTION_TEXT,
            FontWeight::SEMIBOLD,
            ACTION_LINE,
            ACTION_W - 2.0 * (ACTION_PAD_X + ACTION_BORDER),
        )
    })
    .fold(0.0, f32::max);
    2.0 * PAD_Y
        + title
        + GAP
        + body
        + GAP
        + action
        + 2.0 * (ACTION_PAD_Y + ACTION_BORDER)
        + MARGIN_BOTTOM
}

fn action(pal: Palette, id: &'static str, label: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .focus_ring(pal.accent)
        .role(Role::Button)
        .aria_label(label.clone())
        .w(px(ACTION_W))
        .px(px(ACTION_PAD_X))
        .py(px(ACTION_PAD_Y))
        .border(px(ACTION_BORDER))
        .border_color(gpui::rgb(pal.text))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(ACTION_TEXT))
        .line_height(px(ACTION_LINE))
        .font_weight(FontWeight::SEMIBOLD)
        .text_center()
        .cursor_pointer()
        .hover(|s| s.bg(pal.tint(0.06)))
        .child(div().min_w(px(0.0)).child(label))
}

pub(crate) fn card(pal: Palette, cx: &mut Context<Panel>) -> Stateful<Div> {
    let lang = current_language();
    let title = words(lang, LocaleKey::ErrorReportingPromptTitle);
    div()
        .id("error-report-prompt")
        .role(Role::Group)
        .aria_label(title.clone())
        .flex_none()
        .mx(px(MARGIN_X))
        .mb(px(MARGIN_BOTTOM))
        .px(px(PAD_X))
        .py(px(PAD_Y))
        .rounded(px(10.0))
        .bg(pal.tint(0.06))
        .flex()
        .flex_col()
        .gap(px(GAP))
        .text_size(px(TEXT_SIZE))
        .child(
            div()
                .line_height(px(TITLE_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .line_height(px(BODY_LINE))
                .opacity(0.8)
                .child(words(lang, LocaleKey::ErrorReportingHelper)),
        )
        .child(
            div()
                .flex()
                .gap(px(ACTION_GAP))
                .child(
                    action(
                        pal,
                        "error-report-accept",
                        words(lang, LocaleKey::ErrorReportingPromptAccept),
                    )
                    .on_press(cx.listener(|panel, _, window, cx| answer(panel, true, window, cx))),
                )
                .child(
                    action(
                        pal,
                        "error-report-decline",
                        words(lang, LocaleKey::ErrorReportingPromptDecline),
                    )
                    .on_press(cx.listener(|panel, _, window, cx| answer(panel, false, window, cx))),
                ),
        )
}

/// Saves the answer. A failed save keeps the card, so the user can try again.
fn answer(panel: &mut Panel, send: bool, window: &mut Window, cx: &mut Context<Panel>) {
    let write_guard = Settings::lock_writes();
    let mut settings = Settings::load();
    settings.error_reporting_enabled = send;
    settings.error_reporting_prompted = true;
    let saved = settings.save_with_error_reporting_choice();
    drop(write_guard);
    match saved {
        Ok(()) => {
            // The clicked button goes away, so the panel takes the keyboard back.
            window.focus(&panel.focus, cx);
            crate::settings_changed(cx);
        }
        Err(e) => eprintln!("error report prompt: save: {e:#}"),
    }
}
