//! Shared Settings controls drawn like the Tauri Settings (values measured in the GPUI port,
//! apps/desktop-gpui/src/settings_window.rs `group_in`, `field_in`, `toggle`, `button_in`).
//! Frozen contract: pane pieces call these; only the frame piece (C1) may restyle them, and it keeps
//! every signature.

use rune::tok::TextStyle;
use rune::{Color, El, Tx, col, el, row, text};

use super::SettingsWin;

/// Palette for the active theme (GPUI theme.rs `DARK` and `LIGHT`).
pub struct Pal {
    pub bg: Color,
    pub text: Color,
    pub text_2: Color,
    pub accent: Color,
    pub error: Color,
    pub menu_bg: Color,
    pub control: Color,
    pub track: Color,
}

thread_local! {
    static DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Picks the palette for the next `pal()` call. `mod.rs::view()` calls it from `settings.theme`.
pub fn set_theme(dark: bool) {
    DARK.with(|d| d.set(dark));
}

/// Palette for the active theme.
pub fn pal() -> Pal {
    if DARK.with(|d| d.get()) {
        Pal {
            bg: Color::srgb(0x1c1c1e),
            text: Color::srgb(0xf5f5f7),
            text_2: Color::srgb(0x8e8e93),
            accent: Color::srgb(0x0a84ff),
            error: Color::srgb(0xff453a),
            menu_bg: Color::srgb(0x2c2c2e),
            control: Color::srgb(0xe8e8ea),
            track: Color::srgb(0x48484a),
        }
    } else {
        Pal {
            bg: Color::srgb(0xffffff),
            text: Color::srgb(0x1d1d1f),
            text_2: Color::srgb(0x6e6e73),
            accent: Color::srgb(0x007aff),
            error: Color::srgb(0xb91c1c),
            menu_bg: Color::srgb(0xf5f5f7),
            control: Color::srgb(0xffffff),
            track: Color::srgb(0xd1d1d6),
        }
    }
}

/// White overlay at `alpha` (GPUI `Palette::tint` on dark).
pub fn tint(alpha: f32) -> Color {
    Color::srgb(0xffffff).alpha(alpha)
}

/// A titled group box of `fields` separated by hairlines, with an optional footer note.
pub fn group(key: &str, title: Option<&str>, fields: Vec<El>, footer: Option<El>) -> El {
    let p = pal();
    let mut boxed = col()
        .key("box")
        .fill(tint(0.05))
        .border(1.0, tint(0.08))
        .radius(6.0)
        .px(12.0);
    for (n, f) in fields.into_iter().enumerate() {
        if n > 0 {
            boxed = boxed.child(el().key(format!("sep{n}")).h(1.0).fill(tint(0.08)));
        }
        boxed = boxed.child(f);
    }
    let mut g = col().key(key.to_owned());
    if let Some(t) = title {
        g = g.child(
            text(t)
                .key("title")
                .font(TextStyle::new(13.0, 650.0))
                .color(p.text)
                .pl(12.0)
                .mb(8.0),
        );
    }
    g = g.child(boxed);
    if let Some(f) = footer {
        g = g.child(el().key("footer").mt(8.0).px(12.0).child(f));
    }
    g
}

/// One labelled row: label (and optional description) on the left, `control` on the right.
pub fn field(key: &str, label: &str, desc: Option<&str>, control: El) -> El {
    let p = pal();
    let mut left = col().key("text").grow(1.0).min_w(140.0).child(
        text(label)
            .key("label")
            .font(TextStyle::new(13.0, 400.0))
            .color(p.text),
    );
    if let Some(d) = desc {
        left = left.child(
            text(d)
                .key("desc")
                .font(TextStyle::new(12.0, 400.0))
                .color(p.text_2)
                .mt(3.0)
                .wrap(),
        );
    }
    row()
        .key(key.to_owned())
        .py(10.0)
        .gap(12.0)
        .center_y()
        .child(left)
        .child(control.label(label.to_owned()))
}

/// Footer or help text under a group.
pub fn note(t: &str) -> El {
    text(t)
        .font(TextStyle::new(12.0, 400.0))
        .color(pal().text_2)
        .wrap()
}

/// The Tauri switch: 32x18 track, 14 px knob. `flip` gets the new value.
pub fn toggle(key: &str, on: bool, flip: fn(&mut SettingsWin, bool)) -> El {
    let p = pal();
    let (track, knob) = if on {
        (p.accent, Color::srgb(0xffffff))
    } else {
        (tint(0.16), p.control)
    };
    el().key(key.to_owned())
        .role("switch")
        .checked(on)
        .focusable(true)
        .size(32.0, 18.0)
        .radius(9.0)
        .fill(track)
        .on_press(move |s: &mut SettingsWin| flip(s, !on))
        .child(
            el().key("knob")
                .size(14.0, 14.0)
                .absolute(if on { 16.0 } else { 2.0 }, 2.0)
                .radius(7.0)
                .fill(knob),
        )
}

/// `credential-btn`: padding 5 12, semibold, tinted (`primary` uses the accent fill).
pub fn button(key: &str, label: &str, primary: bool, on: fn(&mut SettingsWin, &mut Tx)) -> El {
    let p = pal();
    el().key(key.to_owned())
        .role("button")
        .label(label)
        .focusable(true)
        .px(12.0)
        .py(5.0)
        .radius(6.0)
        .fill(if primary { p.accent } else { tint(0.08) })
        .hover(if primary {
            p.accent.alpha(0.85)
        } else {
            tint(0.14)
        })
        .on_press(on)
        .child(
            text(label)
                .key("label")
                .font(TextStyle::new(12.5, 600.0))
                .color(if primary {
                    Color::srgb(0xffffff)
                } else {
                    p.text
                })
                .a11y_hidden(),
        )
}

/// A dropdown of `(id, label)` options backed by rune_kit::Select. `choose` gets the chosen id.
/// Popups draw into `layer` (the window's overlay list).
pub fn select(
    k: &rune_kit::Kit,
    layer: &mut Vec<El>,
    key: &str,
    options: &[(String, String)],
    current: &str,
    choose: fn(&mut SettingsWin, &str),
) -> El {
    let opts: Vec<rune_kit::SelectOption> = options
        .iter()
        .map(|(id, label)| rune_kit::SelectOption::new(id.clone(), label.clone()))
        .collect();
    rune_kit::Select::options(key.to_owned(), opts)
        .current(Some(current))
        .on_choose(move |s: &mut SettingsWin, id: &str, _tx: &mut Tx| choose(s, id))
        .build(k, layer)
}

/// Placeholder body for a pane whose piece hasn't landed. Pieces replace their call to it.
pub fn not_ported(s: &SettingsWin, title: &str) -> El {
    let _ = s;
    col()
        .key("not-ported")
        .gap(8.0)
        .child(
            text(title)
                .font(TextStyle::new(20.0, 700.0))
                .color(pal().text),
        )
        .child(note("Not ported to Rune yet."))
}
