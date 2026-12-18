//! CodexBar on Rune: skeleton. The tray panel, tray icon and Settings land in later pieces.

use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, col, text};

#[derive(Default)]
struct State {
    providers: usize,
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    col().w_full().h_full().center().gap(8.0).fill(t.bg)
        .child(text("CodexBar").font(type_::TITLE).color(t.text))
        .child(text(format!("{} providers", s.providers)).color(t.text))
}

fn main() {
    rune::run(AppSpec::<State> {
        ..AppSpec::new("CodexBar", (310.0, 520.0), || State { providers: codexbar::core::ProviderId::all().len() }, view)
    });
}
