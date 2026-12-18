use std::path::{Path, PathBuf};
use std::time::Duration;

use codexbar::settings::UpdateChannel;
#[cfg(windows)]
use codexbar::updater::apply_update;
use codexbar::updater::{
    UpdateInfo, UpdateState, check_for_updates_with_channel, download_update, verify_installer_hash,
};
use tokio::sync::watch;

pub const CHECK_TIMEOUT: Duration = Duration::from_secs(15);
pub const NO_INFO: &str = "No update information available";
pub const NO_UPDATE: &str = "No update available to download";
pub const NO_AUTO: &str =
    "This update does not support automatic download. Open the release page instead.";
pub const NO_INSTALLER: &str = "No downloaded update available to apply";
pub const NO_SHA: &str = "Missing SHA256 digest for downloaded update";
pub const TIMEOUT: &str = "Update check timed out";

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Status {
    #[default]
    Idle,
    Checking,
    Available(String),
    Downloading(f32),
    Ready(PathBuf),
    Error(String),
}

#[derive(Debug, Default)]
pub struct UpdateStore {
    pub status: Status,
    pub info: Option<UpdateInfo>,
    pub has_checked: bool,
}

impl UpdateStore {
    pub fn begin_check(&mut self) -> bool {
        if matches!(self.status, Status::Checking | Status::Downloading(_)) {
            return false;
        }
        self.status = Status::Checking;
        self.has_checked = true;
        true
    }

    pub fn finish_check(&mut self, result: Result<Option<UpdateInfo>, String>) {
        match result {
            Ok(Some(info)) => {
                self.status = Status::Available(info.version.clone());
                self.info = Some(info);
            }
            Ok(None) => {
                self.status = Status::Idle;
                self.info = None;
            }
            Err(error) => {
                self.status = Status::Error(error);
                self.info = None;
            }
        }
    }

    pub fn auto_download_due(&self, setting_on: bool) -> bool {
        setting_on
            && matches!(self.status, Status::Available(_))
            && self
                .info
                .as_ref()
                .is_some_and(UpdateInfo::supports_auto_download)
    }

    pub fn begin_download(&mut self) -> Result<UpdateInfo, String> {
        if !matches!(self.status, Status::Available(_)) {
            return Err(NO_UPDATE.to_string());
        }
        let info = self.info.clone().ok_or_else(|| NO_INFO.to_string())?;
        if !info.supports_auto_download() {
            return Err(NO_AUTO.to_string());
        }
        self.status = Status::Downloading(0.0);
        Ok(info)
    }

    pub fn set_progress(&mut self, value: f32) {
        if let Status::Downloading(progress) = &mut self.status {
            *progress = value.clamp(0.0, 1.0);
        }
    }

    pub fn finish_download(&mut self, result: Result<PathBuf, String>) {
        self.status = match result {
            Ok(path) => Status::Ready(path),
            Err(error) => Status::Error(error),
        };
    }

    pub fn fail(&mut self, error: String) {
        self.status = Status::Error(error);
    }

    pub fn ready_install(&self) -> Result<(PathBuf, String), String> {
        let Status::Ready(path) = &self.status else {
            return Err(NO_INSTALLER.to_string());
        };
        let sha256 = self
            .info
            .as_ref()
            .and_then(|info| info.expected_sha256.clone())
            .ok_or_else(|| NO_SHA.to_string())?;
        Ok((path.clone(), sha256))
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime for update checks")
}

pub fn check_blocking(channel: UpdateChannel) -> Result<Option<UpdateInfo>, String> {
    runtime().block_on(async {
        tokio::time::timeout(CHECK_TIMEOUT, check_for_updates_with_channel(channel))
            .await
            .map_err(|_| TIMEOUT.to_string())
    })
}

pub fn download_blocking(
    info: &UpdateInfo,
    progress_tx: watch::Sender<UpdateState>,
) -> Result<PathBuf, String> {
    runtime().block_on(download_update(info, progress_tx))
}

pub fn apply_blocking(path: &Path, sha256: &str) -> Result<(), String> {
    verify_installer_hash(path, sha256)?;
    #[cfg(windows)]
    {
        apply_update(&path.to_path_buf())
    }
    #[cfg(not(windows))]
    {
        Err("Installing an update is only supported on Windows".to_string())
    }
}

#[cfg(test)]
mod tests {
    use codexbar::updater::UpdateDelivery;

    use super::*;

    fn info(delivery: UpdateDelivery, sha: Option<&str>) -> UpdateInfo {
        UpdateInfo {
            version: "1.2.3".to_string(),
            download_url: "https://example.com/setup.exe".to_string(),
            expected_sha256: sha.map(str::to_string),
            release_url: "https://example.com/release".to_string(),
            release_notes: String::new(),
            delivery,
        }
    }

    fn available(info: UpdateInfo) -> UpdateStore {
        UpdateStore {
            status: Status::Available("1.2.3".to_string()),
            info: Some(info),
            has_checked: true,
        }
    }

    #[test]
    fn auto_download_only_when_setting_on_and_update_downloadable() {
        let mut store = available(info(UpdateDelivery::Installer, Some("abc")));
        assert!(store.auto_download_due(true));
        assert!(!store.auto_download_due(false));
        store.info = Some(info(UpdateDelivery::Manual, None));
        assert!(!store.auto_download_due(true));
    }

    #[test]
    fn check_is_blocked_while_checking_or_downloading() {
        let mut store = UpdateStore::default();
        assert!(store.begin_check());
        assert!(!store.begin_check());
        store.finish_check(Ok(None));
        assert!(store.begin_check());
        store.status = Status::Downloading(0.5);
        assert!(!store.begin_check());
    }

    #[test]
    fn finish_check_sets_available_idle_or_error() {
        let mut store = UpdateStore::default();
        store.begin_check();
        store.finish_check(Ok(Some(info(UpdateDelivery::Installer, Some("abc")))));
        assert_eq!(store.status, Status::Available("1.2.3".to_string()));
        assert!(store.has_checked);
        store.begin_check();
        store.finish_check(Ok(None));
        assert_eq!(store.status, Status::Idle);
        store.begin_check();
        store.finish_check(Err("boom".to_string()));
        assert_eq!(store.status, Status::Error("boom".to_string()));
    }

    #[test]
    fn begin_download_guards_and_starts() {
        let mut store = available(info(UpdateDelivery::Installer, Some("abc")));
        let started = store.begin_download().expect("downloadable update");
        assert_eq!(started.version, "1.2.3");
        assert_eq!(store.status, Status::Downloading(0.0));
        assert_eq!(store.begin_download().unwrap_err(), NO_UPDATE);
        let mut manual = available(info(UpdateDelivery::Manual, None));
        assert_eq!(manual.begin_download().unwrap_err(), NO_AUTO);
    }

    #[test]
    fn progress_is_clamped_and_only_kept_while_downloading() {
        let mut store = UpdateStore::default();
        store.set_progress(0.5);
        assert_eq!(store.status, Status::Idle);
        store.status = Status::Downloading(0.0);
        store.set_progress(1.5);
        assert_eq!(store.status, Status::Downloading(1.0));
        store.set_progress(-0.2);
        assert_eq!(store.status, Status::Downloading(0.0));
    }

    #[test]
    fn download_result_sets_ready_or_error() {
        let mut store = UpdateStore::default();
        store.finish_download(Ok(PathBuf::from("setup.exe")));
        assert_eq!(store.status, Status::Ready(PathBuf::from("setup.exe")));
        store.finish_download(Err("network".to_string()));
        assert_eq!(store.status, Status::Error("network".to_string()));
    }

    #[test]
    fn install_needs_ready_state_and_sha() {
        let mut store = UpdateStore {
            status: Status::Ready(PathBuf::from("setup.exe")),
            info: Some(info(UpdateDelivery::Installer, None)),
            has_checked: true,
        };
        assert_eq!(store.ready_install().unwrap_err(), NO_SHA);
        store.info = Some(info(UpdateDelivery::Installer, Some("abc")));
        assert_eq!(
            store.ready_install().expect("ready with sha"),
            (PathBuf::from("setup.exe"), "abc".to_string())
        );
        store.status = Status::Idle;
        assert_eq!(store.ready_install().unwrap_err(), NO_INSTALLER);
    }
}
