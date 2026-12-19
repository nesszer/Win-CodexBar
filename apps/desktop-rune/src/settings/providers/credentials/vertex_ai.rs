//! Tauri: credentials/VertexAiCreds.tsx. Same sign-in file row as Gemini CLI, for the
//! gcloud application-default credentials file.

use super::gemini_cli::{SignInFileCopy, reveal, sign_in_section};
use super::*;

pub(super) fn section(s: &SettingsWin, id: ProviderId) -> El {
    let path = codexbar::host::session::vertexai_credentials_path();
    let copy = SignInFileCopy {
        label: K::CredsVertexAiLabel,
        prefix: K::CredsVertexAiHelperPrefix,
        setup_help: K::CredsVertexAiSetupHelp,
        setup_action: K::CredsVertexAiSetupAction,
        group_key: "provider-vertex-ai-group",
        open_key: "vertex-ai-open-folder",
        setup_key: "vertex-ai-setup",
        open_folder: reveal_vertex_ai,
    };
    sign_in_section(s, id, path.as_deref(), copy)
}

fn reveal_vertex_ai(_s: &mut SettingsWin, _tx: &mut Tx) {
    let Some(path) = codexbar::host::session::vertexai_credentials_path() else {
        return;
    };
    if let Err(err) = reveal(&path) {
        eprintln!("could not reveal the Vertex AI sign-in file: {err}");
    }
}
