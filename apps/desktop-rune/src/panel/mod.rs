//! The tray flyout (TrayPanel). Piece A owns this module, `model.rs` and `theme.rs`.
//! Contract with the shell (piece B), frozen 2026-12-18; change it only through the lead:
//! - `PanelState::from_env()` builds the state (seed from `CODEXBAR_SEED_USAGE_JSON` when set).
//! - `PanelState::set_providers(raw_snapshots_json_values)` swaps in fresh data from the live refresh.
//! - `PanelState::take_actions()` drains footer clicks the shell must act on.
//! - `PanelState::content_height()` is the flyout height in logical px for the current data.
//! - `view` draws the whole flyout.

pub(crate) mod model;
mod theme;

use chrono::{DateTime, Utc};
use codexbar::locale::{LocaleKey, format_locale, get_text};
use codexbar::settings::Language;
use model::{Provider, Row, Spend};
use rune::tok::TextStyle;
use rune::{Color, Cx, El, ScrollSpec, col, el, row, text};
use serde_json::Value;
use theme::{Palette, accent, tint};

const CONTENT_W: f32 = 268.0;
const APP_VERSION: &str = "0.87.0";
const SURFACE_PAD: f32 = 5.0;
const GRID_H: f32 = 46.0;
const GRID_DIVIDER_H: f32 = 13.0;
const SPEND_H: f32 = 75.0;
const CARD_SEP_H: f32 = 15.0;
const FOOTER_H: f32 = 101.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelAction {
    Refresh,
    Settings,
    About,
    Quit,
}

#[derive(Default)]
pub struct PanelState {
    pub raw: Vec<Value>,
    pub actions: Vec<PanelAction>,
    /// None shows the overview; Some(i) shows provider i's card alone.
    pub selected: Option<usize>,
    pub spend: Option<Spend>,
    pub lang: Language,
}

impl PanelState {
    pub fn from_env() -> Self {
        let raw = std::env::var("CODEXBAR_SEED_USAGE_JSON")
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .map(|v| match v {
                Value::Array(items) => items,
                other => vec![other],
            })
            .unwrap_or_default();
        let spend = std::env::var("CODEXBAR_SEED_SPEND_JSON")
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| model::load_spend_from(&text));
        Self {
            raw,
            spend,
            ..Self::default()
        }
    }

    pub fn set_providers(&mut self, raw: Vec<Value>) {
        self.raw = raw;
    }

    pub fn take_actions(&mut self) -> Vec<PanelAction> {
        std::mem::take(&mut self.actions)
    }

    /// Flyout height in logical px for the current data (GPUI layout constants).
    pub fn content_height(&self) -> f32 {
        let cards = self.visible_providers();
        let spend_h = if self.selected.is_none() && self.spend.is_some() {
            SPEND_H
        } else {
            0.0
        };
        let cards_h: f32 = cards.iter().map(card_height).sum::<f32>()
            + CARD_SEP_H * cards.len().saturating_sub(1) as f32;
        2.0 * SURFACE_PAD + GRID_H + GRID_DIVIDER_H + spend_h + cards_h + FOOTER_H
    }

    fn visible_providers(&self) -> Vec<Provider> {
        let all = model::providers_from_values(&self.raw);
        match self.selected.filter(|&i| i < all.len()) {
            Some(i) => vec![all[i].clone()],
            None => all,
        }
    }
}

pub fn view(s: &PanelState, _: &mut Cx<PanelState>) -> El {
    let t = Palette::dark();
    let now = Utc::now();
    let all = model::providers_from_values(&s.raw);
    let selected = s.selected.filter(|&i| i < all.len());

    let mut body = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(0.0)
        .scroll(ScrollSpec::default());
    if selected.is_none() {
        if let Some(spend) = &s.spend {
            body = body.child(spend_section(&t, s.lang, spend));
        }
    }
    let shown: Vec<&Provider> = match selected {
        Some(i) => vec![&all[i]],
        None => all.iter().collect(),
    };
    if shown.is_empty() {
        body = body.child(small(
            get_text(s.lang, LocaleKey::NoProvidersConfigured),
            t.text_2,
        ));
    }
    for (n, p) in shown.iter().enumerate() {
        if n > 0 {
            body = body.child(divider(tint(0.08), 14.0, 7.0));
        }
        body = body.child(card(&t, s.lang, p, now));
    }

    col()
        .w_full()
        .h_full()
        .fill(t.bg)
        .px(SURFACE_PAD)
        .py(1.0)
        .child(tab_bar(&t, s.lang, &all, selected))
        .child(divider(tint(0.08), 14.0, 7.0))
        .child(body)
        .child(footer(&t, s.lang))
}

fn tab_bar(t: &Palette, lang: Language, all: &[Provider], selected: Option<usize>) -> El {
    let overview_fill = if selected.is_none() {
        t.selection
    } else {
        tint(0.0)
    };
    let mut bar = row().w_full().px(16.0).py(8.0).gap(8.0);
    bar = bar.child(
        el().key("tab-overview")
            .label(get_text(lang, LocaleKey::UsageSpendTitle))
            .focusable(true)
            .size(26.0, 30.0)
            .radius(6.0)
            .fill(overview_fill)
            .on_press(|s: &mut PanelState| s.selected = None)
            .child(overview_glyph(t, selected.is_none())),
    );
    for (i, p) in all.iter().enumerate() {
        let is_selected = selected == Some(i);
        let fill = if is_selected { t.selection } else { tint(0.0) };
        let chip_color = if is_selected { t.ink } else { accent(&p.id) };
        let chip = text(p.id.chars().take(2).collect::<String>().to_uppercase())
            .font(TextStyle::new(10.0, 600.0))
            .color(chip_color);
        bar = bar.child(
            el().key(format!("tab-{}", p.id))
                .label(p.name.as_str())
                .focusable(true)
                .size(26.0, 30.0)
                .radius(6.0)
                .fill(fill)
                .on_press(move |s: &mut PanelState| s.selected = Some(i))
                .child(chip),
        );
    }
    bar
}

fn overview_glyph(t: &Palette, active: bool) -> El {
    let c = if active { t.ink } else { t.text };
    let square = |color: Color| el().size(6.0, 6.0).radius(1.0).fill(color);
    col()
        .gap(2.0)
        .px(10.0)
        .py(8.0)
        .child(row().gap(2.0).child(square(c)).child(square(c)))
        .child(row().gap(2.0).child(square(c)).child(square(c)))
}

fn spend_section(t: &Palette, lang: Language, spend: &Spend) -> El {
    col()
        .w_full()
        .px(20.0)
        .py(10.0)
        .gap(2.0)
        .child(
            row()
                .gap(4.0)
                .child(
                    text(get_text(lang, LocaleKey::UsageSpendTitle))
                        .font(TextStyle::new(13.0, 600.0))
                        .color(t.text),
                )
                .child(
                    text(format!("· {}", spend.period))
                        .font(TextStyle::new(13.0, 400.0))
                        .color(t.text_2),
                ),
        )
        .child(
            text(spend.total_text())
                .font(TextStyle::new(17.0, 700.0))
                .color(t.text),
        )
        .child(small(spend.caption(), t.text_2))
}

fn card(t: &Palette, lang: Language, p: &Provider, now: DateTime<Utc>) -> El {
    let accent_color = accent(&p.id);
    let subtitle = row()
        .w_full()
        .justify_between()
        .gap(8.0)
        .child(small(model::relative_updated(p.updated_at, now), t.text_2))
        .child(small(p.plan.clone().unwrap_or_default(), t.text_2));
    let header = col()
        .w_full()
        .gap(2.0)
        .child(
            text(p.name.clone())
                .font(TextStyle::new(13.0, 600.0))
                .color(t.text),
        )
        .child(small(p.email.clone().unwrap_or_default(), t.text_2))
        .child(subtitle);
    let mut content = col()
        .w_full()
        .px(20.0)
        .py(6.0)
        .gap(6.0)
        .child(header)
        .child(divider(tint(0.12), 0.0, 6.0));
    if let Some(err) = &p.error {
        content = content.child(small(err.clone(), t.error));
        return content;
    }
    let mut metrics = col().w_full().gap(12.0);
    for r in model::rows(p, now) {
        metrics = metrics.child(metric(t, lang, &r, accent_color));
    }
    content.child(metrics)
}

fn metric(t: &Palette, lang: Language, r: &Row, accent_color: Color) -> El {
    // Tauri key: "Session 66% left" on the left, the reset text right-aligned, then the bar.
    let head = row()
        .w_full()
        .justify_between()
        .gap(8.0)
        .child(
            text(format!("{} {}", r.label, r.percent_text))
                .font(TextStyle::new(13.0, 600.0))
                .color(t.text),
        )
        .child(small(r.reset_text.clone().unwrap_or_default(), t.text_2));
    let mut m = col()
        .w_full()
        .gap(5.0)
        .child(head)
        .child(bar(t, r, accent_color));
    if let Some(meta) = &r.meta_text {
        m = m.child(small(meta.clone(), t.text_2));
    }
    if let Some(detail) = &r.detail_text {
        m = m.child(small(detail.clone(), t.text_2));
    }
    if r.exhausted {
        m = m.child(small(
            get_text(lang, LocaleKey::DetailWindowExhausted),
            t.error,
        ));
    }
    m
}

const BAR_W: f32 = 268.0;
const BAR_H: f32 = 8.0;

/// The usage bar as adjacent coloured segments: fill, track, warning ticks and the pace marker.
/// Rune's layout has no absolute overlays here, so every overlay splits the row at its edges.
fn bar(t: &Palette, r: &Row, accent_color: Color) -> El {
    let fill_x = BAR_W * r.fill / 100.0;
    let mut overlays: Vec<(f32, f32, Color)> = Vec::new();
    if let Some(p) = r.pace_percent {
        let x = (BAR_W * p / 100.0 - 1.0).clamp(0.0, BAR_W - 2.0);
        let color = if r.pace_deficit { t.deficit } else { t.reserve };
        overlays.push((x, 2.0, color));
    }
    for m in &r.markers {
        let x = (BAR_W * m / 100.0).clamp(0.0, BAR_W - 1.0);
        overlays.push((x, 1.0, t.text.alpha(0.68)));
    }
    let mut cuts: Vec<f32> = vec![0.0, fill_x, BAR_W];
    for (x, w, _) in &overlays {
        cuts.push(*x);
        cuts.push(x + w);
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 0.01);

    let mut bar_row = row().size(BAR_W, BAR_H).radius(BAR_H / 2.0);
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let mid = (a + b) / 2.0;
        let color = overlays
            .iter()
            .find(|(x, w, _)| mid >= *x && mid < x + w)
            .map(|(_, _, c)| *c)
            .unwrap_or(if mid < fill_x {
                accent_color
            } else {
                tint(0.1)
            });
        bar_row = bar_row.child(el().size(b - a, BAR_H).fill(color));
    }
    bar_row
}

fn footer(t: &Palette, lang: Language) -> El {
    col()
        .w_full()
        .padding(0.0)
        .gap(0.0)
        .child(divider(tint(0.08), 14.0, 5.0))
        .child(footer_row(
            t,
            "footer-refresh",
            get_text(lang, LocaleKey::ActionRefresh),
            Some("Ctrl+R"),
            PanelAction::Refresh,
        ))
        .child(footer_row(
            t,
            "footer-settings",
            get_text(lang, LocaleKey::MenuSettings),
            Some("Ctrl+,"),
            PanelAction::Settings,
        ))
        .child(footer_row(
            t,
            "footer-about",
            format_locale(lang, LocaleKey::MenuAboutVersion, &[APP_VERSION]),
            None,
            PanelAction::About,
        ))
        .child(footer_row(
            t,
            "footer-quit",
            get_text(lang, LocaleKey::MenuQuit),
            Some("Ctrl+Q"),
            PanelAction::Quit,
        ))
}

fn footer_row(
    t: &Palette,
    key: &str,
    label: String,
    shortcut: Option<&str>,
    action: PanelAction,
) -> El {
    let mut r = row()
        .key(key)
        .focusable(true)
        .w_full()
        .px(15.0)
        .py(4.0)
        .gap(6.0)
        .justify_between()
        .on_press(move |s: &mut PanelState| s.actions.push(action))
        .child(text(label).font(TextStyle::new(13.0, 400.0)).color(t.text));
    if let Some(keys) = shortcut {
        r = r.child(
            text(keys.to_string())
                .font(TextStyle::new(13.0, 400.0))
                .color(t.text.alpha(0.45)),
        );
    }
    r
}

fn divider(color: Color, margin_x: f32, margin_y: f32) -> El {
    col()
        .w_full()
        .px(margin_x)
        .py(margin_y)
        .child(el::hairline(color).w_full())
}

fn small(content: String, color: Color) -> El {
    text(content).font(TextStyle::new(10.0, 400.0)).color(color)
}

fn card_height(p: &Provider) -> f32 {
    if let Some(err) = &p.error {
        let lines = (err.chars().count() as f32 / 50.0).ceil().clamp(1.0, 4.0);
        return 6.0 + 16.0 + 4.0 + (13.0 * lines).max(18.0) + 6.0;
    }
    let now = Utc::now();
    let rows = model::rows(p, now);
    let metrics: f32 =
        rows.iter().map(row_height).sum::<f32>() + 12.0 * rows.len().saturating_sub(1) as f32;
    6.0 + 33.0 + 6.0 + 1.0 + 16.0 + metrics + 6.0
}

fn row_height(r: &Row) -> f32 {
    let mut h = 16.0 + 8.0 + 6.0 + 13.0;
    for extra in [r.meta_text.is_some(), r.detail_text.is_some(), r.exhausted] {
        if extra {
            h += 6.0 + 13.0;
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    const SEED3: &str = include_str!("../../eval/answer-key/seed3.json");

    #[test]
    fn seed3_parses_three_providers() {
        let mut state = PanelState::default();
        state.set_providers(serde_json::from_str(SEED3).unwrap());
        assert_eq!(model::providers_from_values(&state.raw).len(), 3);
        assert!(state.content_height() > 0.0);
    }

    #[test]
    fn quit_press_pushes_quit_action() {
        let env = Env {
            system_dark: true,
            scale: 2.0,
        };
        let mut rt = Runtime::new(PanelState::default(), view, (310.0, 720.0), env);
        rt.frame(0.0);
        let (x, y) = rt.find("footer-quit").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(rt.state.take_actions(), vec![PanelAction::Quit]);
    }
}
