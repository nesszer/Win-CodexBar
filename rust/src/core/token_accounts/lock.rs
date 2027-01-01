//! Cross-process lock for token account changes.
//!
//! The desktop apps and the CLI each load, change and save the account file.
//! Holding this lock from the load to the save keeps them from dropping each
//! other's changes. It is a `token-accounts.lock` file beside the account file,
//! never the account file itself: Windows file locks are mandatory, so locking
//! that would block readers, and every save replaces it. Reading needs no lock.

use super::{ProviderAccountData, ProviderId, TokenAccountError, TokenAccountStore};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::time::{Duration, Instant};

/// A change holds the lock for one load and save, so a longer wait means the
/// other process is stuck.
const LOCK_WAIT: Duration = Duration::from_secs(5);
const LOCK_POLL: Duration = Duration::from_millis(20);

/// The account file, locked against other writers until this is dropped or
/// saved. Take it before `Settings::lock_writes`, never after. The lock isn't
/// reentrant: [`TokenAccountStore::save`] waits for it too.
pub struct LockedTokenAccounts {
    store: TokenAccountStore,
    _file: File,
}

impl TokenAccountStore {
    /// Lock the account file for a load -> change -> save. Waits for another
    /// holder and gives up with [`TokenAccountError::Busy`].
    pub fn lock(&self) -> Result<LockedTokenAccounts, TokenAccountError> {
        self.lock_within(LOCK_WAIT)
    }

    pub(super) fn lock_within(
        &self,
        wait: Duration,
    ) -> Result<LockedTokenAccounts, TokenAccountError> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.file_path.with_extension("lock"))?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => {
                    return Ok(LockedTokenAccounts {
                        store: Self::with_path(self.file_path.clone()),
                        _file: file,
                    });
                }
                Err(TryLockError::WouldBlock) if started.elapsed() < wait => {
                    std::thread::sleep(LOCK_POLL);
                }
                Err(TryLockError::WouldBlock) => return Err(TokenAccountError::Busy),
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }
    }
}

impl LockedTokenAccounts {
    /// Load all accounts from disk
    pub fn load(&self) -> Result<HashMap<ProviderId, ProviderAccountData>, TokenAccountError> {
        self.store.load()
    }

    /// Load accounts for a specific provider
    pub fn load_provider(
        &self,
        provider: ProviderId,
    ) -> Result<ProviderAccountData, TokenAccountError> {
        self.store.load_provider(provider)
    }

    /// Save all accounts to disk and release the lock
    pub fn save(
        self,
        accounts: &HashMap<ProviderId, ProviderAccountData>,
    ) -> Result<(), TokenAccountError> {
        self.store.write(accounts)
    }

    /// Save accounts for a specific provider and release the lock
    pub fn save_provider(
        self,
        provider: ProviderId,
        data: &ProviderAccountData,
    ) -> Result<(), TokenAccountError> {
        let mut all = self.load()?;
        all.insert(provider, data.clone());
        self.save(&all)
    }
}
