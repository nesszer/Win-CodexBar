//! Update state machine for the About pane (apps/desktop-tauri/src-tauri/src/commands/updater.rs).
//!
//! Ported: the status states (idle, checking, available, downloading, ready, error),
//! the guards on check, download and install, the 15 s check timeout, the messages
//! the Tauri commands return, and the auto-download decision after the start check.
//! Not ported: the Tauri command layer and its shared app state; the periodic
//! background auto-check (the reference has none; see about_pane.rs); and an
//! explicit app exit after the installer starts (the reference's apply step has
//! none either).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use codexbar::settings::UpdateChannel;
use codexbar::updater::{self, UpdateInfo, UpdateState};
use tokio::sync::watch;

pub(crate) const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) const NO_INFO: &str = "No update information available";
pub(crate) const NO_UPDATE: &str = "No update available to download";
pub(crate) const NO_AUTO: &str =
    "This update does not support automatic download. Open the release page instead.";
pub(crate) const NO_INSTALLER: &str = "No downloaded update available to apply";
pub(crate) const NO_SHA: &str = "Missing SHA256 digest for downloaded update";
pub(crate) const TIMEOUT: &str = "Update check timed out";

/// Installer path and SHA-256 of the downloaded update, kept for the install-on-quit step.
static READY_INSTALLER: Mutex<Option<(PathBuf, String)>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum Status {
    #[default]
    Idle,
    Checking,
    Available(String),
    Downloading(f32),
    Ready(PathBuf),
    Error(String),
}

#[derive(Debug, Default)]
pub(crate) struct UpdateStore {
    pub(crate) status: Status,
    pub(crate) info: Option<UpdateInfo>,
    pub(crate) has_checked: bool,
}

impl UpdateStore {
    /// Starts a check. False while a check or a download is already running.
    pub(crate) fn begin_check(&mut self) -> bool {
        if matches!(self.status, Status::Checking | Status::Downloading(_)) {
            return false;
        }
        self.status = Status::Checking;
        self.info = None;
        true
    }

    pub(crate) fn finish_check(&mut self, result: Result<Option<UpdateInfo>, String>) {
        self.has_checked = true;
        match result {
            Ok(Some(info)) => {
                self.status = Status::Available(info.version.clone());
                self.info = Some(info);
            }
            Ok(None) => self.status = Status::Idle,
            Err(message) => self.status = Status::Error(message),
        }
    }

    /// Ok(Some) starts a download the caller must run; Ok(None) means one is already running.
    pub(crate) fn begin_download(&mut self) -> Result<Option<UpdateInfo>, String> {
        if matches!(self.status, Status::Downloading(_)) {
            return Ok(None);
        }
        if !matches!(self.status, Status::Available(_) | Status::Error(_)) {
            return Err(NO_UPDATE.to_string());
        }
        let info = self.info.clone().ok_or_else(|| NO_INFO.to_string())?;
        if !info.supports_auto_download() {
            return Err(NO_AUTO.to_string());
        }
        self.status = Status::Downloading(0.0);
        Ok(Some(info))
    }

    pub(crate) fn set_progress(&mut self, progress: f32) {
        if matches!(self.status, Status::Downloading(_)) {
            self.status = Status::Downloading(progress.clamp(0.0, 1.0));
        }
    }

    pub(crate) fn finish_download(&mut self, result: Result<PathBuf, String>) {
        self.status = match result {
            Ok(path) => Status::Ready(path),
            Err(message) => Status::Error(message),
        };
    }

    pub(crate) fn fail(&mut self, message: String) {
        self.status = Status::Error(message);
    }

    /// Drops the update notice and any downloaded installer.
    pub(crate) fn dismiss(&mut self) {
        self.status = Status::Idle;
        self.info = None;
        forget_ready_installer();
    }

    /// Installer path and expected SHA-256 for a ready update.
    pub(crate) fn ready_install(&self) -> Result<(PathBuf, String), String> {
        let Status::Ready(path) = &self.status else {
            return Err(NO_INSTALLER.to_string());
        };
        let sha = self
            .info
            .as_ref()
            .and_then(|info| info.expected_sha256.clone())
            .ok_or_else(|| NO_SHA.to_string())?;
        Ok((path.clone(), sha))
    }
}

pub(crate) fn remember_ready_installer(path: PathBuf, sha256: String) {
    if let Ok(mut slot) = READY_INSTALLER.lock() {
        *slot = Some((path, sha256));
    }
}

pub(crate) fn forget_ready_installer() {
    if let Ok(mut slot) = READY_INSTALLER.lock() {
        *slot = None;
    }
}

/// Applies a downloaded installer on quit when the user turned on install-on-quit.
/// A failed apply is ignored: the app closes either way, as the Tauri quit path does.
pub(crate) fn install_ready_on_quit() {
    let Some((path, sha256)) = READY_INSTALLER.lock().ok().and_then(|mut slot| slot.take()) else {
        return;
    };
    if codexbar::settings::Settings::load().install_updates_on_quit {
        let _ = apply_blocking(&path, &sha256);
    }
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

/// Runs the check on the calling thread with the 15 s timeout.
/// The reference's `settings.autoDownloadUpdates && update.canDownload` after a check.
pub(crate) fn auto_download_due(
    setting_on: bool,
    status: &Status,
    info: Option<&UpdateInfo>,
) -> bool {
    setting_on
        && matches!(status, Status::Available(_))
        && info.is_some_and(|i| i.supports_auto_download())
}

/// Checks once at launch and downloads the installer when auto-download is on.
/// Returns the available version for the flyout footer.
pub(crate) fn launch_check_blocking() -> Option<String> {
    let s = codexbar::settings::Settings::load();
    let info = check_blocking(s.update_channel).ok()??;
    if s.auto_download_updates
        && info.supports_auto_download()
        && let Some(sha) = info.expected_sha256.clone()
    {
        let (tx, _rx) = watch::channel(UpdateState::Idle);
        if let Ok(path) = download_blocking(info.clone(), tx) {
            remember_ready_installer(path, sha);
        }
    }
    Some(info.version)
}

pub(crate) fn check_blocking(channel: UpdateChannel) -> Result<Option<UpdateInfo>, String> {
    runtime()?.block_on(async {
        tokio::time::timeout(
            CHECK_TIMEOUT,
            updater::check_for_updates_with_channel(channel),
        )
        .await
        .map_err(|_| TIMEOUT.to_string())
    })
}

pub(crate) fn download_blocking(
    info: UpdateInfo,
    progress: watch::Sender<UpdateState>,
) -> Result<PathBuf, String> {
    runtime()?.block_on(updater::download_update(&info, progress))
}

pub(crate) fn apply_blocking(path: &Path, sha256: &str) -> Result<(), String> {
    updater::verify_installer_hash(path, sha256)?;
    updater::apply_update(&path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::updater::UpdateDelivery;

    fn info(delivery: UpdateDelivery, sha: Option<&str>) -> UpdateInfo {
        UpdateInfo {
            version: "1.2.3".into(),
            download_url: "https://example.com/setup.exe".into(),
            expected_sha256: sha.map(str::to_string),
            release_url: "https://example.com/release".into(),
            release_notes: String::new(),
            delivery,
        }
    }

    #[test]
    fn auto_download_only_when_setting_on_and_update_downloadable() {
        let installer = info(UpdateDelivery::Installer, Some("abc"));
        let available = Status::Available("1.2.3".into());
        assert!(auto_download_due(true, &available, Some(&installer)));
        assert!(!auto_download_due(false, &available, Some(&installer)));
        assert!(!auto_download_due(true, &Status::Idle, Some(&installer)));
        assert!(!auto_download_due(true, &available, None));
    }

    #[test]
    fn check_is_blocked_while_checking_or_downloading() {
        let mut s = UpdateStore::default();
        assert!(s.begin_check());
        assert!(!s.begin_check());
        s.status = Status::Downloading(0.5);
        assert!(!s.begin_check());
    }

    #[test]
    fn finish_check_sets_available_idle_or_error() {
        let mut s = UpdateStore::default();
        s.begin_check();
        s.finish_check(Ok(Some(info(UpdateDelivery::Installer, Some("abc")))));
        assert_eq!(s.status, Status::Available("1.2.3".into()));
        assert!(s.info.is_some());
        assert!(s.has_checked);
        s.begin_check();
        s.finish_check(Ok(None));
        assert_eq!(s.status, Status::Idle);
        assert!(s.info.is_none());
        s.begin_check();
        s.finish_check(Err(TIMEOUT.into()));
        assert_eq!(s.status, Status::Error(TIMEOUT.into()));
    }

    #[test]
    fn begin_download_guards_and_starts() {
        let mut s = UpdateStore::default();
        assert_eq!(s.begin_download().unwrap_err(), NO_UPDATE);
        s.status = Status::Available("1.2.3".into());
        assert_eq!(s.begin_download().unwrap_err(), NO_INFO);
        s.info = Some(info(UpdateDelivery::Manual, Some("abc")));
        assert_eq!(s.begin_download().unwrap_err(), NO_AUTO);
        s.info = Some(info(UpdateDelivery::Installer, None));
        assert_eq!(s.begin_download().unwrap_err(), NO_AUTO);
        s.info = Some(info(UpdateDelivery::Installer, Some("abc")));
        assert!(s.begin_download().unwrap().is_some());
        assert_eq!(s.status, Status::Downloading(0.0));
        assert!(s.begin_download().unwrap().is_none());
    }

    #[test]
    fn progress_is_clamped_and_only_kept_while_downloading() {
        let mut s = UpdateStore::default();
        s.set_progress(0.5);
        assert_eq!(s.status, Status::Idle);
        s.status = Status::Downloading(0.0);
        s.set_progress(1.5);
        assert_eq!(s.status, Status::Downloading(1.0));
    }

    #[test]
    fn download_result_sets_ready_or_error() {
        let mut s = UpdateStore::default();
        s.finish_download(Ok(PathBuf::from("setup.exe")));
        assert_eq!(s.status, Status::Ready(PathBuf::from("setup.exe")));
        s.finish_download(Err("network".into()));
        assert_eq!(s.status, Status::Error("network".into()));
    }

    #[test]
    fn install_needs_ready_state_and_sha() {
        let mut s = UpdateStore::default();
        assert_eq!(s.ready_install().unwrap_err(), NO_INSTALLER);
        s.status = Status::Ready(PathBuf::from("setup.exe"));
        s.info = Some(info(UpdateDelivery::Installer, None));
        assert_eq!(s.ready_install().unwrap_err(), NO_SHA);
        s.info = Some(info(UpdateDelivery::Installer, Some("abc")));
        assert_eq!(
            s.ready_install().unwrap(),
            (PathBuf::from("setup.exe"), "abc".to_string())
        );
    }
}
