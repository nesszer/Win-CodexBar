//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/MuseBrowserTeamSection.tsx (120 lines).
//! The Tauri options come from detail rows with the id prefix "browser-team-". The GPUI model has no
//! such rows, so only "Choose" and the saved value (marked unavailable) are listed. The help text is
//! the no-teams line for that reason.
use super::*;

impl SettingsView {
    pub(crate) fn prov_muse_browser_team(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let saved = self.settings.workspace_id(id).trim().to_string();
        let mut options: Vec<(String, SharedString)> =
            vec![(String::new(), self.t(K::MuseBrowserTeamChoose))];
        if !saved.is_empty() {
            let label = format!("{} ({})", saved, self.t(K::MuseBrowserTeamUnavailable));
            options.push((saved.clone(), label.into()));
        }
        let control = self.select(
            "muse-browser-team",
            options,
            &saved,
            |this, v, cx| {
                let Some(id) = this
                    .nav
                    .provider
                    .as_deref()
                    .and_then(ProviderId::from_cli_name)
                else {
                    return;
                };
                this.update(cx, |s| s.set_workspace_id(id, v.to_string()));
            },
            cx,
        );
        Self::group(
            None,
            vec![Self::field(
                self.t(K::MuseBrowserTeamTitle),
                Some(self.t(K::MuseBrowserTeamNoTeams)),
                control,
            )],
            None,
        )
    }
}
