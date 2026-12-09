//! Cross-process lock for Codex account changes.
//!
//! The app's account switch (`switch_active_account`) and the CLI's
//! `promote_account` take this lock, so those two never interleave. Token
//! refresh writes (`fetch_coordination::synchronize_active_copy`,
//! `credentials::save_credentials`) and other `accounts.json` writers do not
//! take it. It is a dedicated
//! `codex-accounts.lock` file in the app support directory. It is never
//! `auth.json` or `accounts.json`: Windows file locks are mandatory, and locking
//! those would block Codex and the app from reading them.
//!
//! Acquisition never blocks. A held lock returns `AccountsLockError::Busy`.
//! The lock is released when the guard drops, because closing the file handle
//! releases its lock.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;

use super::file_locations::app_support_directory;

/// File name of the cross-process lock, inside the app support directory.
pub const ACCOUNTS_LOCK_FILE_NAME: &str = "codex-accounts.lock";

#[derive(Debug, thiserror::Error)]
pub enum AccountsLockError {
    #[error("another CodexBar process is changing Codex accounts")]
    Busy,
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Holds the cross-process accounts lock until dropped.
#[derive(Debug)]
pub struct AccountsLockGuard {
    _file: File,
}

impl AccountsLockGuard {
    /// Take the lock without blocking. Returns `Busy` when another handle, in
    /// this process or another, already holds it.
    pub fn acquire() -> Result<Self, AccountsLockError> {
        let path = app_support_directory().join(ACCOUNTS_LOCK_FILE_NAME);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(AccountsLockError::Busy),
            Err(TryLockError::Error(error)) => Err(AccountsLockError::Io(error)),
        }
    }
}
