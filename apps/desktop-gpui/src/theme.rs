//! Light and dark palettes for the GPUI app.
//!
//! `DARK` holds the values the app shipped with. `LIGHT` comes from the
//! Tauri light tokens (`apps/desktop-tauri/src/styles/tokens-and-forms.css`).

use codexbar::settings::ThemePreference;
use gpui::{Hsla, WindowAppearance, rgba};

/// Colors the views read. Each field is a 0xRRGGBB value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Panel background.
    pub bg: u32,
    /// Primary text.
    pub text: u32,
    /// Secondary text.
    pub text_2: u32,
    /// Accent (buttons, toggles, links).
    pub accent: u32,
    /// Selection highlight.
    pub selection: u32,
    /// Error text (main panel).
    pub error: u32,
    /// Error text (settings window).
    pub error_row: u32,
    /// Pace deficit bar.
    pub deficit: u32,
    /// Pace reserve bar.
    pub reserve: u32,
    /// Menu and popup background.
    pub menu_bg: u32,
    /// Control face (segmented and key chips).
    pub control: u32,
    /// Slider and switch track.
    pub track: u32,
    /// Base ink for translucent overlays: white on dark, black on light.
    pub ink: u32,
    /// Soft text (captions and muted labels).
    pub soft: u32,
}

impl Palette {
    /// The system accent, when Windows has one, replaces the selection highlight
    /// (Tauri's `--mac-selection-bg`). None keeps the palette's own selection.
    pub fn with_system_accent(self, accent: Option<u32>) -> Self {
        match accent {
            Some(selection) => Self { selection, ..self },
            None => self,
        }
    }

    /// `ink` at `alpha` (0.0..=1.0), in place of the old `white(alpha)` helper.
    pub fn tint(&self, alpha: f32) -> Hsla {
        rgba((self.ink << 8) | (alpha * 255.0).round() as u32).into()
    }
}

pub const DARK: Palette = Palette {
    bg: 0x1c1c1e,
    text: 0xf5f5f7,
    text_2: 0x8e8e93,
    accent: 0x0a84ff,
    selection: 0x0078d4,
    error: 0xff3b30,
    error_row: 0xff453a,
    deficit: 0xff3b30,
    reserve: 0x34c759,
    menu_bg: 0x2c2c2e,
    control: 0xe8e8ea,
    track: 0x48484a,
    ink: 0xffffff,
    soft: 0xebebf5,
};

pub const LIGHT: Palette = Palette {
    bg: 0xffffff,
    text: 0x1d1d1f,
    text_2: 0x6e6e73,
    accent: 0x007aff,
    selection: 0x007aff,
    error: 0xb91c1c,
    error_row: 0xb91c1c,
    deficit: 0xff3b30,
    reserve: 0x34c759,
    menu_bg: 0xf5f5f7,
    control: 0xffffff,
    track: 0xd1d1d6,
    ink: 0x000000,
    soft: 0x3c3c43,
};

/// Picks the palette for a saved preference. `Auto` follows the window's
/// appearance; `Light` and `VibrantLight` count as light.
pub fn palette(pref: ThemePreference, appearance: WindowAppearance) -> Palette {
    let light = match pref {
        ThemePreference::Light => true,
        ThemePreference::Dark => false,
        ThemePreference::Auto => matches!(
            appearance,
            WindowAppearance::Light | WindowAppearance::VibrantLight
        ),
    };
    if light { LIGHT } else { DARK }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_preference_ignores_appearance() {
        assert_eq!(
            palette(ThemePreference::Light, WindowAppearance::Dark),
            LIGHT
        );
        assert_eq!(
            palette(ThemePreference::Dark, WindowAppearance::Light),
            DARK
        );
    }

    #[test]
    fn auto_follows_window_appearance() {
        assert_eq!(
            palette(ThemePreference::Auto, WindowAppearance::Light),
            LIGHT
        );
        assert_eq!(
            palette(ThemePreference::Auto, WindowAppearance::VibrantLight),
            LIGHT
        );
        assert_eq!(palette(ThemePreference::Auto, WindowAppearance::Dark), DARK);
        assert_eq!(
            palette(ThemePreference::Auto, WindowAppearance::VibrantDark),
            DARK
        );
    }

    #[test]
    fn system_accent_replaces_only_selection() {
        let accented = DARK.with_system_accent(Some(0xffb900));
        assert_eq!(accented.selection, 0xffb900);
        assert_eq!(accented.accent, DARK.accent);
        assert_eq!(DARK.with_system_accent(None), DARK);
    }

    #[test]
    fn dark_tint_is_white_overlay() {
        assert_eq!(DARK.tint(0.5), rgba(0xffffff80).into());
    }
}

thread_local! {
    static CURRENT: std::cell::Cell<Palette> = const { std::cell::Cell::new(DARK) };
}

/// The palette of the window being drawn. Set at the top of each window's render so
/// shared helpers (`group`, `button`, `field`, `caption`) follow the theme.
pub fn current() -> Palette {
    CURRENT.with(|c| c.get())
}

/// Records the palette for this render pass.
pub fn set_current(pal: Palette) {
    CURRENT.with(|c| c.set(pal));
}
