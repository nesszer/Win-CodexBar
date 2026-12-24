//! The throwaway WebView2 data folder of one sign-in.
//!
//! InPrivate keeps the session in memory, but WebView2 still writes a data
//! folder. A folder of its own keeps the sign-in out of the app's profile,
//! where a second theme would flip the other windows (#240).

use std::path::{Path, PathBuf};
use std::time::Duration;

const PREFIX: &str = "codexbar-signin-";
/// 30 seconds: a busy PC can take several to end the WebView2 processes.
const REMOVE_ATTEMPTS: u32 = 120;
const REMOVE_RETRY_DELAY: Duration = Duration::from_millis(250);

pub(super) struct PrivateProfile(PathBuf);

impl PrivateProfile {
    pub(super) fn create() -> Result<Self, String> {
        Self::create_in(&std::env::temp_dir())
    }

    fn create_in(parent: &Path) -> Result<Self, String> {
        let path = parent.join(format!("{PREFIX}{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&path)
            .map_err(|error| format!("Could not create a private sign-in folder: {error}"))?;
        Ok(Self(path))
    }

    pub(super) fn path(&self) -> &Path {
        &self.0
    }

    /// Deletes the folder, retrying while WebView2 lets go of its files.
    /// [`remove_abandoned`] catches what is left.
    pub(super) async fn remove(self) {
        for _ in 0..REMOVE_ATTEMPTS {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            tokio::time::sleep(REMOVE_RETRY_DELAY).await;
        }
        tracing::warn!("a sign-in folder is still in use; the next start removes it");
    }
}

/// Deletes sign-in folders a crash or a forced exit left behind. Call it at
/// startup, before a sign-in can begin.
pub(crate) fn remove_abandoned() {
    remove_abandoned_in(&std::env::temp_dir());
}

fn remove_abandoned_in(parent: &Path) {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        // `file_type` does not follow links, so a link is never deleted through.
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if is_dir
            && is_profile_name(&entry.file_name().to_string_lossy())
            && let Err(error) = std::fs::remove_dir_all(entry.path())
        {
            tracing::warn!("failed to remove an abandoned sign-in folder: {error}");
        }
    }
}

fn is_profile_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|id| uuid::Uuid::parse_str(id).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_removes_only_abandoned_sign_in_folders() {
        let parent = std::env::temp_dir().join(format!("codexbar-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&parent).unwrap();
        let abandoned = PrivateProfile::create_in(&parent).unwrap();
        std::fs::write(abandoned.path().join("Cookies"), "x").unwrap();
        let unrelated = parent.join(format!("{PREFIX}notes"));
        std::fs::create_dir(&unrelated).unwrap();
        let file = parent.join(format!("{PREFIX}{}", uuid::Uuid::new_v4()));
        std::fs::write(&file, "x").unwrap();

        remove_abandoned_in(&parent);

        assert!(!abandoned.path().exists());
        assert!(unrelated.exists());
        assert!(file.exists());
        std::fs::remove_dir_all(&parent).unwrap();
    }
}
