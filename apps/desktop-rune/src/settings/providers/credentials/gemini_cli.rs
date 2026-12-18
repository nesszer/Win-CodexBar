//! Tauri: credentials/GeminiCliCreds.tsx. Status is "Authenticated" when the OAuth file exists
//! (~/.gemini/oauth_creds.json). The file path shows with an Open folder button; when signed
//! out, the setup help and the setup button (the provider dashboard URL, when one is known) show.
//! Vertex AI uses the same sign-in file layout (see `sign_in_section`).

use super::*;

/// Copy and element keys for a sign-in file group (Gemini CLI, Vertex AI).
pub(super) struct SignInFileCopy {
    pub(super) label: K,
    pub(super) prefix: K,
    pub(super) setup_help: K,
    pub(super) setup_action: K,
    pub(super) group_key: &'static str,
    pub(super) open_key: &'static str,
    pub(super) setup_key: &'static str,
    pub(super) open_folder: fn(&mut SettingsWin, &mut Tx),
}

pub(super) fn section(s: &SettingsWin, id: ProviderId) -> El {
    let path = codexbar::host::session::gemini_cli_credentials_path();
    let copy = SignInFileCopy {
        label: K::CredsGeminiCliLabel,
        prefix: K::CredsGeminiCliHelperPrefix,
        setup_help: K::CredsGeminiCliSetupHelp,
        setup_action: K::CredsGeminiCliSetupAction,
        group_key: "provider-gemini-cli-group",
        open_key: "gemini-cli-open-folder",
        setup_key: "gemini-cli-setup",
        open_folder: reveal_gemini_cli,
    };
    sign_in_section(s, id, path.as_deref(), copy)
}

/// One credentials group: status, the file path or setup help, and the matching button.
pub(super) fn sign_in_section(
    s: &SettingsWin,
    id: ProviderId,
    path: Option<&Path>,
    copy: SignInFileCopy,
) -> El {
    let status = if path.is_some() {
        K::CredsStatusAuthenticated
    } else {
        K::CredsStatusNotSignedIn
    };
    let mut control = col().gap(6.0).child(status_text(&s.t(status)));
    let button = match path {
        Some(path) => {
            control = control.child(status_text(&format!(
                "{} {}",
                s.t(copy.prefix),
                path.display()
            )));
            Some(ui::button(
                copy.open_key,
                &s.t(K::CredsOpenFolderAction),
                false,
                copy.open_folder,
            ))
        }
        None => {
            control = control.child(status_text(&s.t(copy.setup_help)));
            setup_url(s, id)
                .map(|_| ui::button(copy.setup_key, &s.t(copy.setup_action), true, open_setup))
        }
    };
    if let Some(button) = button {
        control = control.child(row().gap(8.0).child(button));
    }
    let field = ui::field(
        &format!("{}-field", copy.group_key),
        &s.t(copy.label),
        None,
        control,
    );
    ui::group(
        copy.group_key,
        Some(&s.t(K::CredentialsSectionTitle)),
        vec![field],
        None,
    )
}

/// Setup link for a provider: the region dashboard, else the login-method dashboard.
fn setup_url(s: &SettingsWin, id: ProviderId) -> Option<String> {
    let provider = instantiate_provider(id);
    provider
        .dashboard_url_for_region(s.settings.api_region(id))
        .or_else(|| {
            provider
                .dashboard_url_for_login_method(None)
                .map(str::to_string)
        })
}

fn open_setup(s: &mut SettingsWin, _tx: &mut Tx) {
    let Some(url) = setup_url(s, active(s)) else {
        return;
    };
    if let Err(err) = open_url(&url) {
        eprintln!("could not open the provider setup page: {err}");
    }
}

fn reveal_gemini_cli(_s: &mut SettingsWin, _tx: &mut Tx) {
    let Some(path) = codexbar::host::session::gemini_cli_credentials_path() else {
        return;
    };
    if let Err(err) = reveal(&path) {
        eprintln!("could not reveal the Gemini CLI sign-in file: {err}");
    }
}

/// Opens the folder that holds a sign-in file with the file selected.
#[cfg(windows)]
pub(super) fn reveal(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("explorer")
        .arg(format!("/select,{}", path.display()))
        .spawn()
        .map(|_| ())
}

#[cfg(not(windows))]
pub(super) fn reveal(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("open")
        .arg("-R")
        .arg(path)
        .spawn()
        .map(|_| ())
}
