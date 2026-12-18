//! Flyout colours: the GPUI dark palette (apps/desktop-gpui/src/theme.rs) as Rune colours.

use rune::Color;

pub struct Palette {
    pub bg: Color,
    pub text: Color,
    pub text_2: Color,
    pub selection: Color,
    pub error: Color,
    pub deficit: Color,
    pub reserve: Color,
    pub ink: Color,
    pub soft: Color,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            bg: Color::srgb(0x1c1c1e),
            text: Color::srgb(0xf5f5f7),
            text_2: Color::srgb(0x8e8e93),
            selection: Color::srgb(0x0078d4),
            error: Color::srgb(0xff3b30),
            deficit: Color::srgb(0xff3b30),
            reserve: Color::srgb(0x34c759),
            ink: Color::srgb(0xffffff),
            soft: Color::srgb(0xebebf5),
        }
    }
}

/// White overlay at `alpha`, as the dark palette's `tint`.
pub fn tint(alpha: f32) -> Color {
    Color::srgb(0xffffff).alpha(alpha)
}

/// Per-provider accent used for bars and tab strips.
pub fn accent(provider_id: &str) -> Color {
    Color::srgb(match provider_id {
        "codex" => 0x49a3b0,
        "claude" => 0xcc7c5e,
        "gemini" => 0xab87ea,
        _ => 0x0a84ff,
    })
}
