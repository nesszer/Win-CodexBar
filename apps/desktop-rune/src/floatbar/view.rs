//! Float bar drawing: the grip, one pill per provider and one cost pill per provider.
//! Colours follow the Tauri float bar (floatbar/FloatBar.tsx) and the GPUI bar.

use codexbar::locale::{LocaleKey as K, get_text};
use codexbar::settings::Settings;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, Tx, col, el, row, text};

use super::FloatState;
use super::model::{self, CostPill, Pill, Segment, Tone};

pub const PAD: f32 = 4.0;

type Rgba = (u32, f32);

struct Palette {
    text: Rgba,
    pill_bg: Rgba,
    ink: u32,
    warn: (u32, u32),
    crit: (u32, u32),
}

impl Palette {
    fn for_settings(settings: &Settings) -> Self {
        let warn = (0xb45309, 0x92400e);
        let crit = (0xb91c1c, 0x991b1b);
        if settings.float_bar_style == "taskbar" {
            Self {
                text: (0x182a36, 0.94),
                pill_bg: (0xd5e7f2, 0.74),
                ink: 0x192f3c,
                warn,
                crit,
            }
        } else if settings.float_bar_dark_text {
            Self {
                text: (0x14161a, 0.95),
                pill_bg: (0xffffff, 0.55),
                ink: 0x14161a,
                warn,
                crit,
            }
        } else {
            Self {
                text: (0xffffff, 0.95),
                pill_bg: (0xffffff, 0.08),
                ink: 0xffffff,
                warn: (0xf59e0b, 0xfbbf24),
                crit: (0xef4444, 0xfca5a5),
            }
        }
    }
}

struct Look {
    k: f32,
    vertical: bool,
    fade: f32,
    pal: Palette,
}

impl Look {
    fn new(settings: &Settings) -> Self {
        Self {
            k: f32::from(settings.float_bar_scale.clamp(75, 200)) / 100.0,
            vertical: settings.float_bar_orientation == "vertical",
            fade: f32::from(settings.float_bar_opacity.clamp(30, 100)) / 100.0,
            pal: Palette::for_settings(settings),
        }
    }

    fn size(&self, v: f32) -> f32 {
        v * self.k
    }

    /// Opacity is applied to every colour's alpha, so text and borders fade together.
    fn paint(&self, c: Rgba) -> Color {
        Color::srgb(c.0).alpha(c.1 * self.fade)
    }

    fn font(&self, size: f32, weight: f32) -> TextStyle {
        TextStyle::new(self.size(size), weight)
    }
}

fn accent_hex(provider_id: &str) -> u32 {
    match provider_id {
        "codex" => 0x49a3b0,
        "claude" => 0xcc7c5e,
        "gemini" => 0xab87ea,
        _ => 0x0a84ff,
    }
}

/// Border colour and text colour of a usage pill for its tone.
fn tone_colors(look: &Look, tone: Tone, provider_id: &str) -> (Rgba, Rgba) {
    match tone {
        Tone::Ok => ((accent_hex(provider_id), 1.0), look.pal.text),
        Tone::Warn => ((look.pal.warn.0, 1.0), (look.pal.warn.1, 1.0)),
        Tone::Crit => ((look.pal.crit.0, 1.0), (look.pal.crit.1, 1.0)),
    }
}

fn grip(look: &Look) -> El {
    let dot = || {
        el().size(look.size(2.0), look.size(2.0))
            .radius(look.size(1.0))
            .fill(look.paint((look.pal.ink, 0.7)))
    };
    let dots_row = || row().gap(look.size(2.0)).children([dot(), dot(), dot()]);
    el().size(look.size(10.0), look.size(16.0))
        .radius(look.size(5.0))
        .fill(look.paint((look.pal.ink, 0.10)))
        .window_drag()
        .child(
            col()
                .px(look.size(4.0))
                .py(look.size(3.0))
                .gap(look.size(2.0))
                .children((0..4).map(|_| dots_row())),
        )
}

fn divider(look: &Look, ink: Rgba) -> El {
    let line = look.paint((ink.0, 0.35));
    if look.vertical {
        el().size(look.size(10.0), 1.0).fill(line)
    } else {
        el().size(1.0, look.size(10.0)).fill(line)
    }
}

fn pill_box(look: &Look, ink: Rgba) -> El {
    let base = if look.vertical {
        col()
    } else {
        row().center_y()
    };
    base.gap(look.size(3.0))
        .px(look.size(5.0))
        .py(look.size(1.0))
        .radius(look.size(8.0))
        .fill(look.paint(look.pal.pill_bg))
        .border(1.0, look.paint(ink))
}

fn segment_el(look: &Look, segment: &Segment, text_color: Rgba) -> El {
    let label = text(segment.label.clone())
        .font(look.font(10.0, 600.0))
        .color(look.paint(text_color));
    let Some(reset) = &segment.reset else {
        return label;
    };
    let faint = (text_color.0, text_color.1 * 0.72);
    let reset_row = row()
        .center_y()
        .gap(look.size(2.0))
        .child(
            text("↻")
                .font(look.font(8.6, 500.0))
                .color(look.paint(faint)),
        )
        .child(
            text(reset.clone())
                .font(look.font(8.6, 500.0))
                .color(look.paint(faint)),
        );
    let base = if look.vertical {
        col()
    } else {
        row().center_y()
    };
    base.gap(look.size(2.0)).child(label).child(reset_row)
}

fn usage_pill(look: &Look, pill: &Pill) -> El {
    let (ink, text_color) = tone_colors(look, pill.tone, &pill.id);
    let mut parts = Vec::new();
    for (i, segment) in pill.segments.iter().enumerate() {
        if i > 0 {
            parts.push(divider(look, ink));
        }
        parts.push(segment_el(look, segment, text_color));
    }
    pill_box(look, ink)
        .key(format!("pill-{}", pill.id))
        .help(model::pill_tooltip(pill))
        .children(parts)
}

fn cost_pill(look: &Look, pill: &CostPill) -> El {
    let accent = (accent_hex(&pill.id), 1.0);
    let mut parts = Vec::new();
    for item in &pill.items {
        if !parts.is_empty() {
            parts.push(divider(look, accent));
        }
        parts.push(
            text(item.clone())
                .font(look.font(10.0, 600.0))
                .color(look.paint(look.pal.text)),
        );
    }
    parts.push(divider(look, accent));
    let faint = (look.pal.text.0, look.pal.text.1 * 0.6);
    parts.push(
        text(pill.estimate.clone())
            .font(look.font(9.0, 500.0))
            .color(look.paint(faint)),
    );
    pill_box(look, accent)
        .key(format!("cost-{}", pill.id))
        .help(model::cost_tooltip(&pill.name, &pill.items, &pill.estimate))
        .children(parts)
}

/// Resizes the window to the strip, so the bar is only as wide as its content.
fn resize_to_strip(s: &mut FloatState, rect: [f32; 4], tx: &mut Tx) {
    let want = (rect[2] + 2.0 * PAD, rect[3] + 2.0 * PAD);
    if (want.0 - s.size.0).abs() > 1.0 || (want.1 - s.size.1).abs() > 1.0 {
        s.size = want;
        tx.resize_window_instant(want);
    }
}

pub fn draw(s: &FloatState, _cx: &mut Cx<FloatState>) -> El {
    let look = Look::new(&s.settings);
    let lang = s.settings.ui_language;
    let shown = model::visible(model::parse_providers(&s.providers), &s.settings);
    let mut items: Vec<El> = model::pills(&shown, &s.settings)
        .iter()
        .map(|pill| usage_pill(&look, pill))
        .collect();
    let costs = model::cost_pills(&shown, &s.settings, lang, &model::today());
    items.extend(costs.iter().map(|pill| cost_pill(&look, pill)));
    if items.is_empty() {
        items.push(text(get_text(lang, K::FloatBarNoProviders)).color(look.paint(look.pal.text)));
    }
    let base = if look.vertical {
        col()
    } else {
        row().center_y()
    };
    let strip = base
        .key("strip")
        .gap(look.size(3.0))
        .on_layout_tx(resize_to_strip)
        .child(grip(&look))
        .children(items);
    el().key("floatbar").px(PAD).py(PAD).child(strip)
}
