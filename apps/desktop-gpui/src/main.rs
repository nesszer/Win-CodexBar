//! Spike: the CodexBar tray panel (TrayPanel flyout) drawn with GPUI instead of
//! Tauri + WebView2. Reads the same CODEXBAR_SEED_USAGE_JSON file as the Tauri
//! proof harness so the eval compares both shells on identical data. Sizes,
//! colors and strings follow the dark Tauri panel as measured over CDP
//! (eval/tauri-dom.json); EVAL.md lists what is and isn't ported.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod model;

use std::borrow::Cow;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    App, AssetSource, Bounds, Context, Div, FocusHandle, FontWeight, Hsla, KeyBinding,
    SharedString, Stateful, Window, WindowBounds, WindowKind, WindowOptions, actions, div, point,
    prelude::*, px, rgb, rgba, size, svg,
};
use gpui_platform::application;
use model::{Provider, Row, Spend};

actions!(codexbar, [RefreshAll, QuitApp, NextProvider, PrevProvider]);

// ── Tokens (dark theme, measured from the Tauri panel) ────────────────
const PANEL_W: f32 = 310.0;
const CONTENT_W: f32 = 268.0;
const FONT: &str = "Segoe UI Variable Text";
/// The Tauri app version the reference panel showed in its About row.
const APP_VERSION: &str = "0.87.0";
const BG: u32 = 0x1c1c1e;
const TEXT: u32 = 0xf5f5f7;
const TEXT_2: u32 = 0x8e8e93;
const SELECTION: u32 = 0x0078d4;
const DEFICIT: u32 = 0xff3b30;
const RESERVE: u32 = 0x34c759;

fn white(alpha: f32) -> Hsla {
    rgba(0xffffff00 | (alpha * 255.0).round() as u32).into()
}

fn accent(id: &str) -> u32 {
    match id {
        "codex" => 0x49a3b0,
        "claude" => 0xcc7c5e,
        "gemini" => 0xab87ea,
        _ => 0x0a84ff,
    }
}

// ── Assets: provider and footer icons, embedded ───────────────────────
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = match path {
            "icons/codex.svg" => include_bytes!("../assets/icons/codex.svg"),
            "icons/claude.svg" => include_bytes!("../assets/icons/claude.svg"),
            "icons/gemini.svg" => include_bytes!("../assets/icons/gemini.svg"),
            "icons/settings.svg" => include_bytes!("../assets/icons/settings.svg"),
            "icons/about.svg" => include_bytes!("../assets/icons/about.svg"),
            "icons/quit.svg" => include_bytes!("../assets/icons/quit.svg"),
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

fn has_icon(id: &str) -> bool {
    matches!(id, "codex" | "claude" | "gemini")
}

// ── Data loading ──────────────────────────────────────────────────────
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn read_env_file(var: &str) -> Option<String> {
    std::fs::read_to_string(std::env::var_os(var)?).ok()
}

fn load_providers() -> Vec<Provider> {
    read_env_file("CODEXBAR_SEED_USAGE_JSON")
        .map(|raw| model::load_providers_from(&raw))
        .unwrap_or_default()
}

fn load_spend() -> Option<Spend> {
    read_env_file("CODEXBAR_SEED_SPEND_JSON").and_then(|raw| model::load_spend_from(&raw))
}

// ── Layout heights (useTrayPanelLayout sizes the window to content) ───
const GRID_H: f32 = 46.0;
const GRID_DIVIDER_H: f32 = 13.0; // 7 + 1 + 5
const SPEND_H: f32 = 75.0;
const CARD_SEP_H: f32 = 15.0; // 7 + 1 + 7
const FOOTER_H: f32 = 101.0;
const SURFACE_PAD: f32 = 5.0;

fn rows_of(p: &Provider) -> Vec<Row> {
    p.windows
        .iter()
        .map(|(label, w, lane)| model::row(label, w, *lane))
        .collect()
}

fn card_height(rows: &[Row]) -> f32 {
    let metrics: f32 = rows
        .iter()
        .map(|r| if r.meta_text.is_some() { 47.0 } else { 28.0 })
        .sum::<f32>()
        + 12.0 * rows.len().saturating_sub(1) as f32;
    6.0 + 33.0 + 6.0 + 1.0 + 16.0 + metrics + 6.0
}

fn visible_indices(providers: &[Provider], selected: Option<usize>) -> Vec<usize> {
    match selected {
        Some(i) if i < providers.len() => vec![i],
        _ => (0..providers.len()).collect(),
    }
}

fn content_height(providers: &[Provider], spend: Option<&Spend>, selected: Option<usize>) -> f32 {
    let visible = visible_indices(providers, selected);
    let cards: f32 = visible
        .iter()
        .map(|&i| card_height(&rows_of(&providers[i])))
        .sum();
    let seps = CARD_SEP_H * visible.len().saturating_sub(1) as f32;
    let spend = if selected.is_none() && spend.is_some() {
        SPEND_H
    } else {
        0.0
    };
    SURFACE_PAD + GRID_H + GRID_DIVIDER_H + spend + cards + seps + 1.0 + FOOTER_H + SURFACE_PAD
}

// ── View ──────────────────────────────────────────────────────────────
struct Panel {
    providers: Vec<Provider>,
    spend: Option<Spend>,
    /// None is Overview (all cards); Some(i) shows provider i only.
    selected: Option<usize>,
    now: f64,
    focus: FocusHandle,
}

impl Panel {
    fn fit_window(&self, window: &mut Window) {
        let h = content_height(&self.providers, self.spend.as_ref(), self.selected);
        window.resize(size(px(PANEL_W), px(h)));
    }

    fn select(&mut self, selected: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            self.fit_window(window);
            cx.notify();
        }
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.providers = load_providers();
        self.spend = load_spend();
        self.now = now_secs();
        if self.selected.is_some_and(|i| i >= self.providers.len()) {
            self.selected = None;
        }
        self.fit_window(window);
        cx.notify();
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        // Overview is slot 0, providers follow.
        let slots = self.providers.len() as isize + 1;
        let current = self.selected.map_or(0, |i| i as isize + 1);
        let next = (current + delta).rem_euclid(slots);
        self.select((next > 0).then(|| next as usize - 1), window, cx);
    }

    fn grid_item(id: SharedString, active: bool) -> Stateful<Div> {
        div()
            .id(id)
            .relative()
            .w(px(26.0))
            .h(px(30.0))
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .when(active, |d| d.bg(rgb(SELECTION)))
            .when(!active, |d| d.hover(|s| s.bg(white(0.1))))
    }

    fn grid(&self, cx: &mut Context<Self>) -> Div {
        let overview = Self::grid_item("grid-overview".into(), self.selected.is_none())
            .child(
                div()
                    .mt(px(6.5))
                    .h(px(17.0))
                    .text_size(px(16.0))
                    .line_height(px(17.0))
                    .text_color(rgb(0xffffff))
                    .child("⊞"),
            )
            .on_click(cx.listener(|this, _, window, cx| this.select(None, window, cx)));
        let mut row = div()
            .h(px(GRID_H))
            .px(px(16.0))
            .pt(px(8.0))
            .flex()
            .gap(px(8.0))
            .child(overview);
        for (i, p) in self.providers.iter().enumerate() {
            let active = self.selected == Some(i);
            let color = accent(&p.id);
            let icon = if has_icon(&p.id) {
                svg()
                    .path(SharedString::from(format!("icons/{}.svg", p.id)))
                    .size(px(17.0))
                    .text_color(if active { rgb(0xffffff) } else { rgb(color) })
                    .into_any_element()
            } else {
                div()
                    .size(px(17.0))
                    .text_size(px(10.0))
                    .child(p.name.chars().take(2).collect::<String>())
                    .into_any_element()
            };
            let pct = model::switcher_percent(p) as f32;
            let mut button = Self::grid_item(format!("grid-{}", p.id).into(), active)
                .child(div().mt(px(6.5)).child(icon));
            if !active {
                button = button.child(
                    div()
                        .absolute()
                        .left(px(3.0))
                        .top(px(26.0))
                        .w(px(20.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(white(0.1))
                        .child(
                            div()
                                .h_full()
                                .w(px(20.0 * pct / 100.0))
                                .rounded(px(1.0))
                                .bg(rgb(color)),
                        ),
                );
            }
            row = row.child(button.on_click(
                cx.listener(move |this, _, window, cx| this.select(Some(i), window, cx)),
            ));
        }
        row
    }

    fn spend_section(spend: &Spend) -> Div {
        let total = match spend.total {
            Some(t) => format!(
                "{}${t:.2}",
                if spend.included < spend.considered {
                    "~"
                } else {
                    ""
                }
            ),
            None => "—".into(),
        };
        div()
            .px(px(20.0))
            .py(px(10.0))
            .child(
                div()
                    .h(px(16.0))
                    .flex()
                    .text_size(px(13.0))
                    .line_height(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Usage & Spend")
                    .child(
                        div()
                            .ml(px(3.5))
                            .text_color(rgb(TEXT_2))
                            .child(format!("· {}", spend.period)),
                    ),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .h(px(22.0))
                    .text_size(px(17.0))
                    .line_height(px(22.0))
                    .font_weight(FontWeight::BOLD)
                    .child(total),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .h(px(13.0))
                    .text_size(px(10.0))
                    .line_height(px(13.0))
                    .text_color(rgb(TEXT_2))
                    .child(format!(
                        "{} of {} providers have spend · local/provider estimates",
                        spend.included, spend.considered
                    )),
            )
    }

    fn bar(r: &Row, color: u32) -> Div {
        let x = |pct: f64| CONTENT_W * pct as f32 / 100.0;
        // UsageProgressBar masks: the panel shows through a gap at 90%, then a
        // thin tick sits on top.
        let strip = |pct: f64, w: f32, c: Hsla| {
            div()
                .absolute()
                .top_0()
                .left(px(x(pct) - w / 2.0))
                .w(px(w))
                .h(px(6.0))
                .bg(c)
        };
        let gap: Hsla = rgba((BG << 8) | 0xe6).into();
        let mut bar = div()
            .relative()
            .mt(px(6.0))
            .w(px(CONTENT_W))
            .h(px(6.0))
            .child(div().absolute().size_full().rounded(px(3.0)).bg(white(0.1)))
            .child(
                div()
                    .absolute()
                    .h_full()
                    .w(px(x(r.fill)))
                    .rounded(px(3.0))
                    .bg(rgb(color)),
            );
        for &m in &r.markers {
            bar = bar.child(strip(m, 5.0, gap));
        }
        if let Some(p) = r.pace_percent {
            bar = bar.child(strip(p, 6.0, gap));
        }
        for &m in &r.markers {
            bar = bar.child(strip(m, 1.0, rgba(0xf5f5f7ad).into()));
        }
        if let Some(p) = r.pace_percent {
            let c = if r.pace_deficit { DEFICIT } else { RESERVE };
            bar = bar.child(strip(p, 2.0, rgb(c).into()));
        }
        bar
    }

    fn small(text: String) -> Div {
        div()
            .h(px(13.0))
            .text_size(px(10.0))
            .line_height(px(13.0))
            .text_color(rgb(TEXT_2))
            .child(text)
    }

    fn metric(r: &Row, color: u32) -> Div {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(16.0))
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .line_height(px(16.0))
                            .font_weight(FontWeight::MEDIUM)
                            .child(format!("{} {}", r.label, r.percent_text)),
                    )
                    .children(r.reset_text.clone().map(|t| Self::small(t).mt(px(3.0)))),
            )
            .child(Self::bar(r, color))
            .children(r.meta_text.clone().map(|t| Self::small(t).mt(px(6.0))))
    }

    fn card(&self, p: &Provider) -> Div {
        let rows = rows_of(p);
        let color = accent(&p.id);
        let subtitle = p
            .error
            .clone()
            .unwrap_or_else(|| model::relative_updated(p.updated_at, self.now));
        div()
            .px(px(20.0))
            .py(px(6.0))
            .child(
                div()
                    .h(px(16.0))
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .line_height(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(p.name.clone()),
                    )
                    .children(p.email.clone().map(|e| {
                        div()
                            .mt(px(2.0))
                            .h(px(14.0))
                            .text_size(px(11.0))
                            .line_height(px(14.0))
                            .text_color(rgb(TEXT_2))
                            .child(e)
                    })),
            )
            .child(
                div()
                    .mt(px(4.0))
                    .h(px(13.0))
                    .flex()
                    .justify_between()
                    .child(Self::small(subtitle))
                    .children(p.plan.clone().map(Self::small)),
            )
            .child(div().mt(px(6.0)).h(px(1.0)).bg(white(0.12)))
            .child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .children(rows.iter().map(|r| Self::metric(r, color))),
            )
    }

    fn footer_row(
        id: &'static str,
        label: SharedString,
        icon: Option<&'static str>,
        shortcut: Option<&'static str>,
        height: f32,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .group(id)
            .relative()
            .h(px(height))
            .px(px(15.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .absolute()
                    .left(px(6.0))
                    .right(px(6.0))
                    .top(px(2.0))
                    .bottom(px(2.0))
                    .rounded(px(6.0))
                    .group_hover(id, |s| s.bg(rgb(SELECTION))),
            )
            .children(icon.map(|path| {
                svg()
                    .path(path)
                    .size(px(16.0))
                    .text_color(rgb(TEXT))
                    .group_hover(id, |s| s.text_color(rgb(0xffffff)))
            }))
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.0))
                    .line_height(px(16.0))
                    .group_hover(id, |s| s.text_color(rgb(0xffffff)))
                    .child(label),
            )
            .children(shortcut.map(|s| {
                div()
                    .text_size(px(13.0))
                    .line_height(px(16.0))
                    .text_color(rgba(0xebebf573))
                    .group_hover(id, |st| st.text_color(rgb(0xffffff)))
                    .child(s)
            }))
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        div()
            .mt(px(1.0))
            .flex()
            .flex_col()
            .child(div().mx(px(14.0)).mt(px(5.0)).h(px(1.0)).bg(white(0.08)))
            .child(
                Self::footer_row("refresh", "Refresh".into(), None, Some("Ctrl+R"), 24.0)
                    .mt(px(5.0))
                    .on_click(cx.listener(|this, _, window, cx| this.refresh(window, cx))),
            )
            .child(
                // The spike has no Settings window; the row only highlights.
                Self::footer_row(
                    "settings",
                    "Settings...".into(),
                    Some("icons/settings.svg"),
                    Some("Ctrl+,"),
                    22.0,
                ),
            )
            .child(Self::footer_row(
                "about",
                format!("About CodexBar (v{APP_VERSION})").into(),
                Some("icons/about.svg"),
                None,
                22.0,
            ))
            .child(
                Self::footer_row(
                    "quit",
                    "Quit".into(),
                    Some("icons/quit.svg"),
                    Some("Ctrl+Q"),
                    22.0,
                )
                .on_click(|_, _, cx| cx.quit()),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut stack = div().flex().flex_col();
        for (n, i) in visible_indices(&self.providers, self.selected)
            .into_iter()
            .enumerate()
        {
            if n > 0 {
                stack = stack.child(div().mx(px(14.0)).my(px(7.0)).h(px(1.0)).bg(white(0.08)));
            }
            stack = stack.child(self.card(&self.providers[i]));
        }
        let spend = self
            .spend
            .as_ref()
            .filter(|_| self.selected.is_none())
            .map(Self::spend_section);
        div()
            .id("panel")
            .key_context("Panel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &RefreshAll, window, cx| this.refresh(window, cx)))
            .on_action(cx.listener(|this, _: &NextProvider, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PrevProvider, window, cx| this.step(-1, window, cx)))
            .on_action(|_: &QuitApp, _, cx| cx.quit())
            .size_full()
            .bg(rgb(BG))
            .font_family(FONT)
            .text_color(rgb(TEXT))
            .text_size(px(13.0))
            .px(px(1.0))
            .py(px(SURFACE_PAD))
            .flex()
            .flex_col()
            .child(self.grid(cx))
            .child(
                div()
                    .mx(px(14.0))
                    .mt(px(7.0))
                    .mb(px(5.0))
                    .h(px(1.0))
                    .bg(white(0.08)),
            )
            .children(spend)
            .child(stack)
            .child(self.footer(cx))
    }
}

/// CODEXBAR_PROOF_WINDOW_ORIGIN=<x>,<y> places the panel like the Tauri proof
/// harness; otherwise it sits at the top right of the primary display.
fn window_origin(cx: &App) -> gpui::Point<gpui::Pixels> {
    let env = std::env::var("CODEXBAR_PROOF_WINDOW_ORIGIN").ok();
    if let Some((x, y)) = env.as_deref().and_then(|v| {
        let (x, y) = v.split_once(',')?;
        Some((x.trim().parse::<f32>().ok()?, y.trim().parse::<f32>().ok()?))
    }) {
        return point(px(x), px(y));
    }
    match cx.primary_display() {
        Some(d) => {
            let b = d.bounds();
            point(
                b.origin.x + b.size.width - px(PANEL_W + 7.0),
                b.origin.y + px(9.0),
            )
        }
        None => point(px(0.0), px(0.0)),
    }
}

fn main() {
    let providers = load_providers();
    let spend = load_spend();
    application().with_assets(Assets).run(move |cx: &mut App| {
        cx.bind_keys([
            KeyBinding::new("ctrl-r", RefreshAll, None),
            KeyBinding::new("ctrl-q", QuitApp, None),
            KeyBinding::new("right", NextProvider, None),
            KeyBinding::new("left", PrevProvider, None),
        ]);
        let height = content_height(&providers, spend.as_ref(), None);
        let bounds = Bounds::new(window_origin(cx), size(px(PANEL_W), px(height)));
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                kind: WindowKind::PopUp,
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    Panel {
                        providers,
                        spend,
                        selected: None,
                        now: now_secs(),
                        focus,
                    }
                })
            },
        )
        .detach_and_log_err(cx);
    });
}
