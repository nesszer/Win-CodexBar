//! Providers pane Kiro credentials: whether the Kiro CLI is found, and a button to reveal it. Owned by piece C3. Ported from the GPUI providers pane (credentials_dispatcher/kiro.rs); Tauri: credentials/KiroCreds.tsx.

use codexbar::providers::kiro::find_kiro_cli;

use super::gemini_cli::reveal;
use super::*;

pub(super) fn section(s: &SettingsWin) -> El {
    let cli = find_kiro_cli();
    let status = if cli.is_some() {
        s.t(K::CredsStatusAvailable)
    } else {
        s.t(K::CredsStatusUnavailable)
    };
    let control = col().gap(6.0).child(status_text(&status));
    let control = match &cli {
        Some(path) => control
            .child(status_text(&format!(
                "{} {}",
                s.t(K::CredsKiroHelperAvailablePrefix),
                path.display()
            )))
            .child(row().gap(8.0).child(ui::button(
                "kiro-open-folder",
                &s.t(K::CredsOpenFolderAction),
                false,
                reveal_kiro,
            ))),
        None => control.child(status_text(&s.t(K::CredsKiroHelperMissing))),
    };
    let field = ui::field(
        "provider-kiro-field",
        &s.t(K::CredsKiroLabel),
        None,
        control,
    );
    ui::group(
        "provider-kiro-group",
        Some(&s.t(K::CredentialsSectionTitle)),
        vec![field],
        None,
    )
}

fn reveal_kiro(_s: &mut SettingsWin, _tx: &mut Tx) {
    if let Some(path) = find_kiro_cli() {
        if let Err(error) = reveal(&path) {
            eprintln!("could not open {}: {error}", path.display());
        }
    }
}
