//! Codex account management: discovery, authentication, switching, removal.
//!
//! Port of `windows/.../account_manager.py` (MIT). Manages isolated managed
//! homes under `managed-homes/`, discovers the ambient `~/.codex` identity, and
//! switches the active identity by swapping `auth.json` into the ambient home,
//! rewriting the Codex Desktop `creator_id` global state and backing up/restoring
//! the desktop session.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use thiserror::Error;
use uuid::Uuid;

use super::accounts_lock::{AccountsLockError, AccountsLockGuard};
use super::api::CodexApiError;
use super::credentials::{
    AuthBackedIdentity, copy_private_file, identity_from_credentials, load_identity,
    parse_credentials_json, write_auth_contents, write_private_file,
};
use super::file_locations::{
    ambient_codex_home, auth_backups_directory, codex_desktop_session_root,
    desktop_session_snapshot_path, ensure_directories, managed_homes_directory,
};
use super::login_runner::{CodexLoginOutcome, CodexLoginRunner, ManagedLoginProcess};
use super::models::{CodexAccount, CodexAccountSource, utc_now};
use super::registry_log::{RegistryOperation, log_home_deletion};
use super::stores::AccountStore;

/// Friendly account manager error.
#[derive(Debug, Error)]
pub enum CodexAccountManagerError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl From<CodexApiError> for CodexAccountManagerError {
    fn from(value: CodexApiError) -> Self {
        CodexAccountManagerError::Message(value.to_string())
    }
}

/// Result of switching the active account.
#[derive(Debug, Clone, serde::Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct CodexSwitchResult {
    #[cfg_attr(feature = "ts", ts(as = "String"))]
    pub switch_id: Uuid,
    pub materialized_account: Option<CodexAccount>,
    pub backup_path: Option<PathBuf>,
    pub ambient_account: Option<CodexAccount>,
    pub desktop_session_backup_path: Option<PathBuf>,
    pub desktop_session_restore_path: Option<PathBuf>,
    pub desktop_session_restore_exists: bool,
}

/// Result of promoting an account to the live ambient identity.
#[derive(Debug, Clone)]
pub struct CodexPromoteResult {
    /// App-managed home that now holds the displaced live account, if any.
    pub materialized_account: Option<CodexAccount>,
    pub ambient_account: Option<CodexAccount>,
    /// Backup of the different `auth.json` a reused managed home held before
    /// the live snapshot replaced it.
    pub replaced_managed_auth_backup: Option<PathBuf>,
    /// Whether the live `auth.json` was replaced; false when the target was
    /// already the live account.
    pub replaced_live_auth: bool,
}

/// Discovers, authenticates and switches Codex accounts.
#[derive(Debug, Default)]
pub struct CodexAccountManager;

impl CodexAccountManager {
    pub fn new() -> Self {
        Self
    }

    /// Start a `codex login` into a fresh managed home.
    pub fn add_managed_account(
        &self,
        handle: Option<&ManagedLoginProcess>,
    ) -> Result<CodexAccount, CodexAccountManagerError> {
        ensure_directories()?;
        let home_path = managed_homes_directory().join(Uuid::new_v4().to_string());
        fs::create_dir_all(&home_path)?;

        match self.authenticate_account(&home_path, CodexAccountSource::ManagedByApp, None, handle)
        {
            Ok(account) => Ok(account),
            Err(error) => {
                // Best-effort teardown of the fresh managed home on failure;
                // a removal error cannot change the authentication outcome.
                if fs::remove_dir_all(&home_path).is_ok() {
                    log_home_deletion(RegistryOperation::AddOrReauth);
                }
                Err(error)
            }
        }
    }

    /// Re-run `codex login` for an existing account.
    pub fn reauthenticate(
        &self,
        account: &CodexAccount,
        handle: Option<&ManagedLoginProcess>,
    ) -> Result<CodexAccount, CodexAccountManagerError> {
        // Keep credential replacement exclusive with provider reads and
        // refreshes, just like an account switch.
        let _credentials = super::CREDENTIAL_OPERATIONS.blocking_write();
        self.authenticate_account(
            &account.codex_home_path,
            account.source,
            Some(account),
            handle,
        )
    }

    /// Remove app-owned managed homes matching this account, keeping any home
    /// another saved account still references (upstream #4342).
    pub fn remove_managed_files_if_owned(
        &self,
        account: &CodexAccount,
        saved_accounts: &[CodexAccount],
    ) -> Result<(), CodexAccountManagerError> {
        if !account.source.owns_files() {
            return Ok(());
        }

        let root = fs::canonicalize(managed_homes_directory())
            .unwrap_or_else(|_| managed_homes_directory());
        let targets = self.managed_home_paths_matching(account)?;

        for target in targets {
            let resolved = fs::canonicalize(&target).unwrap_or_else(|_| target.clone());
            let relative = resolved.strip_prefix(&root).map_err(|_| {
                CodexAccountManagerError::Message(
                    "This path is not an app-managed home directory.".to_string(),
                )
            })?;
            if relative.as_os_str().is_empty() {
                return Err(CodexAccountManagerError::Message(
                    "Refusing to remove the managed-homes root.".to_string(),
                ));
            }
            let still_referenced = saved_accounts.iter().any(|saved| {
                saved.id != account.id
                    && managed_home_key(&saved.codex_home_path) == managed_home_key(&target)
            });
            if target.exists() && !still_referenced {
                fs::remove_dir_all(&target)?;
                log_home_deletion(RegistryOperation::Remove);
            }
        }
        Ok(())
    }

    /// Discover managed homes and merge them against the stored accounts.
    pub fn discover_managed_accounts(
        &self,
        existing: &[CodexAccount],
    ) -> Result<Vec<CodexAccount>, CodexAccountManagerError> {
        ensure_directories()?;
        let mut discovered = Vec::new();
        let mut entries: Vec<PathBuf> = fs::read_dir(managed_homes_directory())?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|path| path.is_dir())
            .collect();
        entries.sort_by_key(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default()
        });
        for home_path in entries {
            if let Some(account) = self.discovered_managed_account(&home_path, existing) {
                discovered.push(account);
            }
        }
        Ok(discovered)
    }

    /// Discover the ambient `~/.codex` account.
    pub fn discover_ambient_account(&self, existing: &[CodexAccount]) -> Option<CodexAccount> {
        let home_path = ambient_codex_home();
        if !home_path.is_dir() {
            return None;
        }
        let contents = fs::read_to_string(home_path.join("auth.json")).ok()?;
        ambient_account_from_contents(&contents, &home_path, existing)
    }

    /// Switch the ambient identity to `target`, materializing the previous
    /// ambient account as managed and preserving the desktop session.
    pub fn switch_active_account(
        &self,
        target: &CodexAccount,
        existing: &[CodexAccount],
    ) -> Result<CodexSwitchResult, CodexAccountManagerError> {
        // Called by the shell's blocking worker: keep the guard here so
        // cancelling its async caller cannot release it before the copy ends.
        let _credentials = super::CREDENTIAL_OPERATIONS.blocking_write();
        ensure_directories()?;
        let _accounts_lock = acquire_accounts_lock()?;

        let target_auth_path = target.codex_home_path.join("auth.json");
        if !target_auth_path.exists() {
            return Err(CodexAccountManagerError::Message(
                "The selected account does not contain `auth.json`.".to_string(),
            ));
        }

        let ambient_account = self.discover_ambient_account(existing);
        if ambient_account
            .as_ref()
            .is_some_and(|ambient| ambient.matches(target))
        {
            // A no-op must not replace auth or restore/clear the live session.
            return Ok(CodexSwitchResult {
                switch_id: Uuid::new_v4(),
                materialized_account: None,
                backup_path: None,
                ambient_account,
                desktop_session_backup_path: None,
                desktop_session_restore_path: None,
                desktop_session_restore_exists: false,
            });
        }
        let session_root = codex_desktop_session_root();
        let mut materialized_account: Option<CodexAccount> = None;
        if let Some(ambient) = &ambient_account {
            let is_ambient = ambient.source == CodexAccountSource::Ambient;
            if is_ambient && !ambient.matches(target) {
                materialized_account = Some(self.materialize_as_managed(ambient)?);
            }
        }

        let mut desktop_session_backup_path: Option<PathBuf> = None;
        let mut desktop_session_restore_path: Option<PathBuf> = None;
        let mut desktop_session_restore_exists = false;
        if session_root.is_some() {
            if let Some(materialized) = &materialized_account {
                desktop_session_backup_path =
                    Some(desktop_session_snapshot_path(&materialized.codex_home_path));
            }
            let snapshot_path = desktop_session_snapshot_path(&target.codex_home_path);
            desktop_session_restore_path = Some(snapshot_path.clone());
            desktop_session_restore_exists = path_has_children(&snapshot_path);
        }

        fs::create_dir_all(ambient_codex_home())?;
        let backup_path = self.backup_ambient_auth()?;
        copy_private_file(&target_auth_path, &ambient_codex_home().join("auth.json"))?;
        self.sync_ambient_global_state(
            ambient_account
                .as_ref()
                .and_then(CodexAccount::effective_workspace_account_id),
            self.target_account_id(target)?,
        );

        Ok(CodexSwitchResult {
            switch_id: Uuid::new_v4(),
            materialized_account,
            backup_path,
            ambient_account: self.discover_ambient_account(existing),
            desktop_session_backup_path,
            desktop_session_restore_path,
            desktop_session_restore_exists,
        })
    }

    /// Make `target` the live ambient account, keeping the displaced live
    /// account in an app-managed home first.
    ///
    /// Offline: it reads and copies auth files and never refreshes tokens.
    /// Unlike `switch_active_account`, it does not touch the Codex Desktop
    /// session or global state.
    ///
    /// Known race: `fetch_coordination::synchronize_active_copy` and
    /// `credentials::save_credentials` write the ambient `auth.json` without
    /// the accounts lock, so a token refresh in another process can still write
    /// it between the final recheck and the replace.
    pub fn promote_account(
        &self,
        target: &CodexAccount,
        existing: &[CodexAccount],
    ) -> Result<CodexPromoteResult, CodexAccountManagerError> {
        self.promote_account_with_recheck_hook(target, existing, || {})
    }

    /// Promote with `before_recheck` run after the displaced account is
    /// preserved and before both auth files are re-read. Tests use it to
    /// simulate a concurrent change.
    fn promote_account_with_recheck_hook(
        &self,
        target: &CodexAccount,
        existing: &[CodexAccount],
        before_recheck: impl FnOnce(),
    ) -> Result<CodexPromoteResult, CodexAccountManagerError> {
        self.promote_account_with_hooks(target, existing, || {}, || {}, before_recheck)
    }

    /// Promote with `before_destination` run just before a reused managed home
    /// is revalidated and replaced, `after_destination_write` run after the
    /// displaced copy is written and before it is read back, and
    /// `before_recheck` as above. Tests use them to simulate a concurrent
    /// change.
    fn promote_account_with_hooks(
        &self,
        target: &CodexAccount,
        existing: &[CodexAccount],
        before_destination: impl FnOnce(),
        after_destination_write: impl FnOnce(),
        before_recheck: impl FnOnce(),
    ) -> Result<CodexPromoteResult, CodexAccountManagerError> {
        // Called by the shell's blocking worker: keep the guards in this frame.
        let _credentials = super::CREDENTIAL_OPERATIONS.blocking_write();
        ensure_directories()?;
        let _accounts_lock = acquire_accounts_lock()?;

        let ambient_home = ambient_codex_home();
        if path_is_inside(&ambient_home, &managed_homes_directory()) {
            return Err(CodexAccountManagerError::Message(
                "The live Codex home is inside the app-managed homes directory, so it will not be replaced."
                    .to_string(),
            ));
        }

        let target_auth_path = target.codex_home_path.join("auth.json");
        if !target_auth_path.is_file() {
            return Err(CodexAccountManagerError::Message(
                "The selected account does not contain `auth.json`.".to_string(),
            ));
        }
        let target_contents = fs::read_to_string(&target_auth_path)?;
        let target_identity = identity_from_credentials(&parse_credentials_json(&target_contents)?);

        // The selected row's home may have been signed in as someone else.
        // Checked before the already-live answer, so a stale row is never
        // reported as live. A selected-workspace mismatch gets its own
        // message below instead.
        let target_on_disk = candidate_account(
            target_identity.clone(),
            &target.codex_home_path,
            CodexAccountSource::ManagedByApp,
        );
        // A legacy row with no workspace or provider id is matched by email,
        // as `repair_destination` does.
        let legacy_email_match = target.effective_workspace_account_id().is_none()
            && target.normalized_email_hint().is_some()
            && target_on_disk.normalized_email_hint() == target.normalized_email_hint()
            && match (
                target.normalized_auth_subject(),
                target_on_disk.normalized_auth_subject(),
            ) {
                (Some(saved), Some(on_disk)) => saved == on_disk,
                _ => true,
            };
        if !target.selected_workspace_differs_from_auth_default(
            target_identity.provider_account_id.as_deref(),
        ) && !legacy_email_match
            && !target_on_disk.matches(target)
        {
            return Err(CodexAccountManagerError::Message(
                "The selected account's auth.json now holds a different account, so it was not promoted. Nothing was replaced."
                    .to_string(),
            ));
        }
        let live_auth_path = ambient_home.join("auth.json");
        let live_contents = read_optional_auth(&live_auth_path)?;
        // Derive the live identity from the same snapshot that is preserved,
        // never from a second read of the file.
        let ambient_account = live_contents
            .as_deref()
            .and_then(|contents| ambient_account_from_contents(contents, &ambient_home, existing));
        if ambient_account
            .as_ref()
            .is_some_and(|ambient| ambient.matches(target))
        {
            return Ok(CodexPromoteResult {
                materialized_account: None,
                ambient_account,
                replaced_managed_auth_backup: None,
                replaced_live_auth: false,
            });
        }
        // Upstream `requiredTargetAuthMaterial`: the promoted live account must
        // carry an email so the app can identify it afterwards.
        if target_identity.email.is_none() {
            return Err(CodexAccountManagerError::Message(
                "The selected account's auth.json has no email, so it was not promoted. Nothing was replaced."
                    .to_string(),
            ));
        }
        // Upstream `targetManagedAccountWorkspaceDiffersFromAuthDefault`: Codex
        // would use the auth file's default workspace, not the selected one.
        if target.selected_workspace_differs_from_auth_default(
            target_identity.provider_account_id.as_deref(),
        ) {
            return Err(CodexAccountManagerError::Message(
                "The selected workspace differs from the default workspace in the account's auth.json, so it was not promoted. Nothing was replaced."
                    .to_string(),
            ));
        }
        if live_contents.is_some() && ambient_account.is_none() {
            return Err(CodexAccountManagerError::Message(
                "The live Codex auth.json could not be read as an account, so it was not replaced."
                    .to_string(),
            ));
        }

        // The ambient account is only derived from live contents, so the two
        // are either both present or both absent here.
        let (materialized_account, replaced_managed_auth_backup) =
            match (&ambient_account, &live_contents) {
                (Some(ambient), Some(live)) => {
                    let (preserved, backup) = self.preserve_displaced_live(
                        ambient,
                        live,
                        target,
                        existing,
                        before_destination,
                        after_destination_write,
                    )?;
                    (Some(preserved), backup)
                }
                _ => (None, None),
            };
        // Every error past this point names the backup of a replaced home.
        let backup_note = replaced_managed_auth_backup
            .as_ref()
            .map(|path| {
                format!(
                    " The managed home's previous auth.json is backed up in {}.",
                    path.display()
                )
            })
            .unwrap_or_default();
        // Errors without their own text get the backup note too.
        let noted = |error: CodexAccountManagerError| match error {
            CodexAccountManagerError::Io(error) if !backup_note.is_empty() => {
                CodexAccountManagerError::Message(format!("{error}.{backup_note}"))
            }
            other => other,
        };
        // Upstream commits the displaced account to the store before the swap,
        // so `list` shows it and it can be promoted back.
        let materialized_account = match materialized_account {
            Some(preserved) => Some(register_preserved(preserved).map_err(|error| {
                CodexAccountManagerError::Message(format!(
                    "The displaced live account could not be saved to accounts.json ({:?}). Nothing was replaced.{backup_note}",
                    error.kind()
                ))
            })?),
            None => None,
        };

        before_recheck();
        if read_optional_auth(&target_auth_path)
            .map_err(&noted)?
            .as_deref()
            != Some(target_contents.as_str())
        {
            return Err(CodexAccountManagerError::Message(format!(
                "The selected account's auth.json changed while it was being promoted. Nothing was replaced; try again.{backup_note}"
            )));
        }
        if read_optional_auth(&live_auth_path).map_err(&noted)? != live_contents {
            return Err(CodexAccountManagerError::Message(format!(
                "The live Codex auth.json changed while it was being promoted. Nothing was replaced; try again.{backup_note}"
            )));
        }
        // Upstream `verifyPreservedLiveAuth`: the swap removes the only other
        // copy, so the preserved home must hold the exact live snapshot.
        if let (Some(preserved), Some(live)) = (&materialized_account, &live_contents)
            && !preserved_auth_matches(preserved, live).map_err(&noted)?
        {
            return Err(CodexAccountManagerError::Message(format!(
                "The copy of the live account in {} does not match the live auth.json. Nothing was replaced; try again.{backup_note}",
                preserved.codex_home_path.display()
            )));
        }

        fs::create_dir_all(&ambient_home)
            .map_err(CodexAccountManagerError::from)
            .map_err(&noted)?;
        write_auth_contents(&ambient_home, target_contents.as_bytes())
            .map_err(CodexAccountManagerError::from)
            .map_err(&noted)?;

        let kept = match &materialized_account {
            Some(preserved) => format!(
                "The displaced account's auth.json is kept in {}.{backup_note}",
                preserved.codex_home_path.display()
            ),
            None => "There was no previous live account to keep.".to_string(),
        };
        // Past the replace, a read error must still report that live changed.
        let live_now = read_optional_auth(&live_auth_path).ok().flatten();
        if live_now.as_deref() != Some(target_contents.as_str()) {
            return Err(CodexAccountManagerError::Message(format!(
                "The live Codex auth.json was replaced, but it no longer matches the promoted account; another process may have written it. {kept}"
            )));
        }
        if let (Some(preserved), Some(live)) = (&materialized_account, &live_contents)
            && !preserved_auth_matches(preserved, live).unwrap_or(false)
        {
            return Err(CodexAccountManagerError::Message(format!(
                "The live Codex auth.json was replaced, but the displaced account's copy in {} changed afterwards. Check that home before removing it.{backup_note}",
                preserved.codex_home_path.display()
            )));
        }

        Ok(CodexPromoteResult {
            materialized_account,
            ambient_account: self.discover_ambient_account(existing),
            replaced_managed_auth_backup,
            replaced_live_auth: true,
        })
    }

    /// Write the exact live snapshot into an app-managed home before promote
    /// replaces the live `auth.json`, returning that home and the backup of a
    /// different `auth.json` it held before.
    ///
    /// Unlike `materialize_as_managed`, it always writes `live_contents`: the
    /// live file is about to be replaced, so a freshness check must not keep an
    /// older copy. Port of upstream `CodexDisplacedLivePreservationPlanner`:
    /// refresh the first saved home (by home key) that holds the live identity,
    /// else repair a saved home whose metadata names it, else import a fresh
    /// home. Beyond upstream, an unsaved managed home on disk that already
    /// holds the live identity also counts as a refresh destination, and the
    /// same identity is backed up before a reused home's `auth.json` is
    /// replaced. Upstream `validateDestinationAuth` revalidates the home just
    /// before the write: a home that now names another account is rejected,
    /// and so is a refresh home that can no longer be read.
    fn preserve_displaced_live(
        &self,
        ambient: &CodexAccount,
        live_contents: &str,
        target: &CodexAccount,
        existing: &[CodexAccount],
        before_destination: impl FnOnce(),
        after_destination_write: impl FnOnce(),
    ) -> Result<(CodexAccount, Option<PathBuf>), CodexAccountManagerError> {
        // Match against the live auth itself, never a saved fallback hint.
        let live_identity = identity_from_credentials(&parse_credentials_json(live_contents)?);
        let live = candidate_account(
            live_identity,
            &ambient.codex_home_path,
            CodexAccountSource::Ambient,
        );
        let excluded = [
            managed_home_key(&target.codex_home_path),
            managed_home_key(&ambient.codex_home_path),
        ];
        // A link or junction can name the live or target home under another path.
        let protected = [&ambient.codex_home_path, &target.codex_home_path];
        let aliases_protected = |home: &Path| {
            protected.iter().any(|other| {
                same_file(home, other)
                    || same_file(&home.join("auth.json"), &other.join("auth.json"))
            })
        };
        let mut stored: Vec<&CodexAccount> = existing
            .iter()
            .filter(|account| {
                account.source == CodexAccountSource::ManagedByApp
                    && account.id != target.id
                    && !excluded.contains(&managed_home_key(&account.codex_home_path))
                    && !aliases_protected(&account.codex_home_path)
            })
            .collect();
        stored.sort_by_key(|account| managed_home_key(&account.codex_home_path));
        let stored_keys: Vec<String> = stored
            .iter()
            .map(|account| managed_home_key(&account.codex_home_path))
            .collect();

        // Refresh: saved identity and the home's auth both name the live
        // account. Duplicates are allowed; the first by home key wins.
        // Each destination carries the id of the saved row that owns it, so the
        // preserved account keeps that row's id rather than the id the ambient
        // match happened to pick (duplicate homes can disagree).
        let mut refresh: Vec<(String, PathBuf, Option<Uuid>)> = stored
            .iter()
            .filter(|account| {
                account.matches(&live)
                    && home_auth_account(&account.codex_home_path)
                        .is_some_and(|on_disk| on_disk.matches(&live))
            })
            .map(|account| {
                (
                    managed_home_key(&account.codex_home_path),
                    account.codex_home_path.clone(),
                    Some(account.id),
                )
            })
            .chain(
                self.managed_homes_matching(&live)?
                    .into_iter()
                    .map(|home| (managed_home_key(&home), home, None))
                    .filter(|(key, home, _)| {
                        !excluded.contains(key)
                            && !stored_keys.contains(key)
                            && !aliases_protected(home)
                    }),
            )
            .collect();
        refresh.sort_by(|a, b| a.0.cmp(&b.0));

        let (destination, saved_id, is_refresh) = match refresh.into_iter().next() {
            Some((_, home, id)) => (home, id, true),
            None => match self.repair_destination(&stored, &live)? {
                Some(account) => (account.codex_home_path.clone(), Some(account.id), false),
                // Upstream `liveIdentityMissingForPreservation`: a new home
                // needs an email, or the account could never be promoted back.
                None if live.normalized_email_hint().is_none() => {
                    return Err(CodexAccountManagerError::Message(
                        "The live Codex auth.json has no email, so it could not be kept as a managed account. Nothing was replaced."
                            .to_string(),
                    ));
                }
                None => (
                    managed_homes_directory().join(Uuid::new_v4().to_string()),
                    None,
                    false,
                ),
            },
        };
        let destination = std::path::absolute(&destination).unwrap_or(destination);
        let destination_key = managed_home_key(&destination);
        let mut preserved = managed_copy_of(ambient, destination.clone());
        match saved_id {
            Some(id) => preserved.id = id,
            // Never reuse an id that a saved row for another home already owns.
            None if existing.iter().any(|account| {
                account.id == preserved.id
                    && managed_home_key(&account.codex_home_path) != destination_key
            }) =>
            {
                preserved.id = Uuid::new_v4();
            }
            None => {}
        }

        before_destination();
        // Never destroy the bytes a reused home held: back them up first, and
        // replace nothing when the backup fails.
        let auth_path = destination.join("auth.json");
        let previous = match fs::read(&auth_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            // Upstream readFailure: a home that cannot be read is never replaced.
            Err(_) => {
                return Err(CodexAccountManagerError::Message(
                    UNREADABLE_HOME.to_string(),
                ));
            }
        };
        // A refresh home was chosen because its auth named the live account;
        // one that lost its auth.json since then is rejected, not rewritten.
        if previous.is_none() && is_refresh {
            return Err(CodexAccountManagerError::Message(
                UNREADABLE_HOME.to_string(),
            ));
        }
        // Upstream `validateDestinationAuth`: external writers do not share our
        // lock, so the home may have changed since it was chosen. A home that
        // now holds another account is never replaced. One that no longer
        // parses is replaced only when it was a repair destination.
        if let Some(bytes) = &previous {
            let on_disk = std::str::from_utf8(bytes)
                .ok()
                .and_then(|text| parse_credentials_json(text).ok())
                .map(|credentials| identity_from_credentials(&credentials))
                // The same predicate as `home_auth_account`: no email and no
                // account id means no account.
                .filter(|identity| {
                    identity.email.is_some() || identity.provider_account_id.is_some()
                })
                .map(|identity| {
                    candidate_account(identity, &destination, CodexAccountSource::ManagedByApp)
                });
            match on_disk {
                Some(account) if account.matches(&live) => {}
                Some(_) => {
                    return Err(CodexAccountManagerError::Message(
                        "The managed home for the live Codex account changed to a different account while it was being promoted, so nothing was replaced."
                            .to_string(),
                    ));
                }
                None if is_refresh => {
                    return Err(CodexAccountManagerError::Message(
                        UNREADABLE_HOME.to_string(),
                    ));
                }
                None => {}
            }
        }
        let replaced_backup = match &previous {
            Some(bytes) if bytes.as_slice() != live_contents.as_bytes() => {
                // Back up the bytes that were just validated, not a second read.
                let backup_path = unused_backup_path("managed-auth");
                write_private_file(&backup_path, bytes)?;
                Some(backup_path)
            }
            _ => None,
        };
        // Read the written copy back before the caller commits its fingerprint
        // to accounts.json (upstream verifies preserved bytes first).
        let write = fs::create_dir_all(&destination)
            .and_then(|()| write_auth_contents(&destination, live_contents.as_bytes()))
            .map_err(CodexAccountManagerError::from);
        // Test seam: a concurrent writer may change the copy before it is read back.
        after_destination_write();
        let write = write.and_then(|()| match fs::read(&auth_path) {
                Ok(written) if written == live_contents.as_bytes() => Ok(()),
                Ok(_) => Err(CodexAccountManagerError::Message(format!(
                    "The copy of the live account written to {} does not match the live auth.json, so the live account was not replaced.",
                    destination.display()
                ))),
                Err(error) => Err(error.into()),
            });
        if let Err(error) = write {
            return Err(match &replaced_backup {
                Some(backup) => CodexAccountManagerError::Message(format!(
                    "{}. The managed home's previous auth.json is backed up in {}.",
                    error.to_string().trim_end_matches('.'),
                    backup.display()
                )),
                None => error,
            });
        }
        Ok((preserved, replaced_backup))
    }

    /// Upstream repair rule: a saved account whose metadata names the live
    /// account (same workspace, and same email when live has one, or a legacy
    /// no-workspace account with the same email) and whose home is missing or
    /// unreadable. Rejects when such a home readably holds another account.
    fn repair_destination<'a>(
        &self,
        stored: &[&'a CodexAccount],
        live: &CodexAccount,
    ) -> Result<Option<&'a CodexAccount>, CodexAccountManagerError> {
        let live_workspace = live.effective_workspace_account_id();
        let live_email = live.normalized_email_hint();
        // Upstream `liveAuthIdentity.identity != .unresolved`: a live account
        // with neither email nor workspace names no saved row to repair.
        if live_email.is_none() && live_workspace.is_none() {
            return Ok(None);
        }
        let candidates: Vec<&'a CodexAccount> = stored
            .iter()
            .copied()
            .filter(|account| {
                let saved_workspace = account.effective_workspace_account_id();
                if let Some(live_workspace) = &live_workspace
                    && saved_workspace.as_ref() == Some(live_workspace)
                {
                    return live_email.is_none() || account.normalized_email_hint() == live_email;
                }
                saved_workspace.is_none() && account.normalized_email_hint() == live_email
            })
            .collect();
        let with_workspace: Vec<&'a CodexAccount> = candidates
            .iter()
            .copied()
            .filter(|account| account.effective_workspace_account_id().is_some())
            .collect();
        let destinations = if with_workspace.is_empty() {
            candidates
        } else {
            with_workspace
        };

        if destinations.iter().any(|account| {
            home_auth_account(&account.codex_home_path)
                .is_some_and(|on_disk| !on_disk.matches(live))
        }) {
            return Err(CodexAccountManagerError::Message(
                "The saved home for the live Codex account now holds a different account, so it was not replaced."
                    .to_string(),
            ));
        }

        let first_with_workspace = destinations
            .iter()
            .find(|account| account.effective_workspace_account_id().is_some());
        let repaired = match first_with_workspace {
            Some(account) if home_auth_account(&account.codex_home_path).is_none() => {
                Some(*account)
            }
            _ => destinations
                .iter()
                .find(|account| account.effective_workspace_account_id().is_none())
                .copied(),
        };
        Ok(repaired)
    }

    /// Copy the ambient account into an app-managed home.
    ///
    /// Reuses the managed home already holding this account's credentials when
    /// one exists. Minting a fresh home on every call let repeated switches
    /// accumulate one duplicate directory per switch, each holding a copy of
    /// whatever `auth.json` happened to be ambient at the time.
    pub fn materialize_as_managed(
        &self,
        account: &CodexAccount,
    ) -> Result<CodexAccount, CodexAccountManagerError> {
        ensure_directories()?;

        let source_auth_path = account.codex_home_path.join("auth.json");
        if !source_auth_path.exists() {
            return Err(CodexAccountManagerError::Message(
                "The current active account does not contain `auth.json`.".to_string(),
            ));
        }

        let destination_home = match self.existing_managed_home_matching(account) {
            Some(existing) => {
                let existing_auth_path = existing.join("auth.json");
                // Never let a stale ambient file overwrite newer managed
                // credentials; that turns a working account into a dead one.
                if credentials_are_at_least_as_fresh(&source_auth_path, &existing_auth_path) {
                    copy_private_file(&source_auth_path, &existing_auth_path)?;
                }
                existing
            }
            None => {
                let fresh_home = managed_homes_directory().join(Uuid::new_v4().to_string());
                fs::create_dir_all(&fresh_home)?;
                copy_private_file(&source_auth_path, &fresh_home.join("auth.json"))?;
                fresh_home
            }
        };

        Ok(managed_copy_of(account, destination_home))
    }

    fn backup_ambient_auth(&self) -> Result<Option<PathBuf>, CodexAccountManagerError> {
        ensure_directories()?;
        let auth_path = ambient_codex_home().join("auth.json");
        if !auth_path.exists() {
            return Ok(None);
        }
        let backup_path =
            auth_backups_directory().join(format!("ambient-auth-{}.json", timestamp_slug()));
        copy_private_file(&auth_path, &backup_path)?;
        Ok(Some(backup_path))
    }

    fn target_account_id(&self, target: &CodexAccount) -> Result<Option<String>, CodexApiError> {
        if let Some(account_id) = target.effective_workspace_account_id() {
            return Ok(Some(account_id));
        }
        let identity = load_identity(&target.codex_home_path)?;
        Ok(identity.provider_account_id)
    }

    fn sync_ambient_global_state(
        &self,
        previous_account_id: Option<String>,
        target_account_id: Option<String>,
    ) {
        let Some(target_account_id) = target_account_id else {
            return;
        };
        for file_name in [".codex-global-state.json", ".codex-global-state.json.bak"] {
            self.rewrite_creator_id(
                &ambient_codex_home().join(file_name),
                previous_account_id.as_deref(),
                &target_account_id,
            );
        }
    }

    fn rewrite_creator_id(
        &self,
        path: &Path,
        previous_account_id: Option<&str>,
        target_account_id: &str,
    ) {
        if !path.exists() {
            return;
        }
        let Ok(content) = fs::read_to_string(path) else {
            return;
        };
        let Ok(mut payload) = serde_json::from_str::<serde_json::Value>(&content) else {
            return;
        };
        if !payload.is_object() {
            return;
        }
        let Some(atom_state) = payload
            .get_mut("electron-persisted-atom-state")
            .and_then(|value| value.as_object_mut())
        else {
            return;
        };
        let Some(environment) = atom_state
            .get_mut("environment")
            .and_then(|value| value.as_object_mut())
        else {
            return;
        };
        let Some(creator_id) = environment.get("creator_id") else {
            return;
        };
        let Some(updated) =
            updated_creator_id(creator_id.as_str(), previous_account_id, target_account_id)
        else {
            return;
        };
        if updated == creator_id.as_str().unwrap_or_default() {
            return;
        }
        environment.insert("creator_id".to_string(), serde_json::Value::String(updated));
        let Ok(encoded) = serde_json::to_string_pretty(&payload) else {
            return;
        };
        // Best-effort teardown: persisting the rewritten payload is advisory
        // and a write error cannot change the in-memory rewrite result.
        let _written_payload = fs::write(path, format!("{encoded}\n"));
    }

    /// Find app-managed homes holding credentials for `account`.
    ///
    /// Results are sorted by `managed_home_key` and deduplicated, so repeated
    /// calls return the same order and the same first element regardless of
    /// filesystem iteration order. The first entry is the canonical reuse
    /// target for `materialize_as_managed`; all entries are removal targets
    /// for `remove_managed_files_if_owned`. Returns `Err` when the
    /// managed-homes directory is unreadable; `remove` surfaces the error and
    /// `materialize` falls back to creating a fresh home.
    fn managed_homes_matching(
        &self,
        account: &CodexAccount,
    ) -> Result<Vec<PathBuf>, CodexAccountManagerError> {
        let mut matches: Vec<(String, PathBuf)> = fs::read_dir(managed_homes_directory())?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|home_path| home_path.is_dir())
            .filter(|home_path| {
                self.discovered_managed_account(home_path, std::slice::from_ref(account))
                    .is_some_and(|candidate| candidate.matches(account))
            })
            .map(|home_path| {
                let resolved =
                    std::path::absolute(&home_path).unwrap_or_else(|_| home_path.clone());
                (managed_home_key(resolved.as_path()), resolved)
            })
            .collect();
        matches.sort_by(|a, b| a.0.cmp(&b.0));
        matches.dedup_by(|a, b| a.0 == b.0);
        Ok(matches.into_iter().map(|(_, path)| path).collect())
    }

    /// Find an app-managed home that already holds credentials for `account`.
    ///
    /// Returns `None` when no managed home matches or the directory is
    /// unreadable — callers then create a fresh home, matching the previous
    /// behaviour.
    fn existing_managed_home_matching(&self, account: &CodexAccount) -> Option<PathBuf> {
        self.managed_homes_matching(account)
            .ok()?
            .into_iter()
            .next()
    }

    fn managed_home_paths_matching(
        &self,
        account: &CodexAccount,
    ) -> Result<Vec<PathBuf>, CodexAccountManagerError> {
        ensure_directories()?;
        if self
            .discovered_managed_account(&account.codex_home_path, &[])
            .is_some_and(|fresh| !fresh.matches(account))
        {
            return Err(CodexAccountManagerError::Message(
                "This managed home now belongs to a different account. Refresh the account list before removing it.".into(),
            ));
        }
        let mut targets: Vec<PathBuf> = vec![
            std::path::absolute(&account.codex_home_path)
                .unwrap_or_else(|_| account.codex_home_path.clone()),
        ];
        // The account's own home is always first; skip the walk's duplicate
        // of it so removal never processes the same home twice.
        let head_key = managed_home_key(targets[0].as_path());
        targets.extend(
            self.managed_homes_matching(account)?
                .into_iter()
                .filter(|home| managed_home_key(home.as_path()) != head_key),
        );
        Ok(targets)
    }

    fn authenticate_account(
        &self,
        home_path: &Path,
        source: CodexAccountSource,
        existing: Option<&CodexAccount>,
        handle: Option<&ManagedLoginProcess>,
    ) -> Result<CodexAccount, CodexAccountManagerError> {
        let result = CodexLoginRunner::run(home_path, Duration::from_secs(180), handle);

        match &result.outcome {
            CodexLoginOutcome::Cancelled => {
                return Err(CodexAccountManagerError::Message(
                    "Account setup cancelled.".to_string(),
                ));
            }
            CodexLoginOutcome::MissingBinary => {
                return Err(CodexAccountManagerError::Message(
                    "Codex CLI could not be found. Install Codex Desktop or the Codex CLI, then restart CodexBar.".to_string(),
                ));
            }
            CodexLoginOutcome::TimedOut(_) => {
                return Err(CodexAccountManagerError::Message(
                    "The Codex sign-in flow timed out.".to_string(),
                ));
            }
            CodexLoginOutcome::LaunchFailed(output) => {
                return Err(CodexAccountManagerError::Message(format!(
                    "Failed to start the Codex sign-in flow: {output}"
                )));
            }
            CodexLoginOutcome::Failed(output) => {
                return Err(CodexAccountManagerError::Message(format!(
                    "The Codex sign-in flow did not complete.\n{output}"
                )));
            }
            CodexLoginOutcome::Success(_) => {}
        }

        let identity = load_identity(home_path)?;
        if identity.email.is_none() && identity.provider_account_id.is_none() {
            return Err(CodexAccountManagerError::Message(
                "Sign-in completed, but the account identity could not be read.".to_string(),
            ));
        }

        let now = utc_now();
        let mut authenticated = CodexAccount::new(
            existing
                .map(|account| account.id)
                .unwrap_or_else(Uuid::new_v4),
            existing.and_then(|account| account.nickname.clone()),
            identity
                .email
                .clone()
                .or_else(|| existing.and_then(|account| account.email_hint.clone())),
            identity
                .auth_subject
                .clone()
                .or_else(|| existing.and_then(|account| account.auth_subject.clone())),
            provider_account_id_after_auth(&identity, existing),
            home_path.to_path_buf(),
            source,
            existing.map(|account| account.created_at).unwrap_or(now),
            now,
            Some(now),
        );
        authenticated.workspace_account_id =
            existing.and_then(|account| account.workspace_account_id.clone());
        Ok(authenticated)
    }

    fn discovered_managed_account(
        &self,
        home_path: &Path,
        existing: &[CodexAccount],
    ) -> Option<CodexAccount> {
        if !home_path.is_dir() {
            return None;
        }
        let auth_path = home_path.join("auth.json");
        if !auth_path.exists() {
            return None;
        }
        let identity = load_identity(home_path).ok()?;
        if identity.email.is_none() && identity.provider_account_id.is_none() {
            return None;
        }

        let discovered_at = directory_timestamp(home_path);
        let candidate = candidate_account(
            identity.clone(),
            home_path,
            CodexAccountSource::ManagedByApp,
        );
        let matched = existing.iter().find(|account| candidate.matches(account));
        Some(build_discovered_account(
            matched,
            identity,
            home_path.to_path_buf(),
            CodexAccountSource::ManagedByApp,
            discovered_at,
        ))
    }
}

pub(super) fn candidate_account(
    identity: AuthBackedIdentity,
    home_path: &Path,
    source: CodexAccountSource,
) -> CodexAccount {
    CodexAccount::new(
        Uuid::new_v4(),
        None,
        identity.email.clone(),
        identity.auth_subject.clone(),
        identity.provider_account_id.clone(),
        home_path.to_path_buf(),
        source,
        utc_now(),
        utc_now(),
        None,
    )
}

/// The ambient account described by `contents`, a snapshot of the live
/// `auth.json` in `home_path`, merged against `existing`. `None` when the
/// contents are not an account.
fn ambient_account_from_contents(
    contents: &str,
    home_path: &Path,
    existing: &[CodexAccount],
) -> Option<CodexAccount> {
    let identity = identity_from_credentials(&parse_credentials_json(contents).ok()?);
    if identity.email.is_none() && identity.provider_account_id.is_none() {
        return None;
    }

    let candidate = candidate_account(identity.clone(), home_path, CodexAccountSource::Ambient);
    let matched = existing.iter().find(|account| candidate.matches(account));
    let discovered_at = directory_timestamp(home_path);
    Some(build_discovered_account(
        matched,
        identity,
        home_path.to_path_buf(),
        CodexAccountSource::Ambient,
        discovered_at,
    ))
}

/// Whether `a` and `b` resolve to the same existing file or directory.
fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Save `preserved` to `accounts.json`, re-read under the accounts lock. The
/// row that already owns its home is updated and keeps its id; otherwise a
/// new row is added, with a fresh id if its id is already taken.
fn register_preserved(mut preserved: CodexAccount) -> std::io::Result<CodexAccount> {
    let store = AccountStore::new();
    let (mut accounts, removed) = store.load()?;
    let home = preserved.standardized_home_path();
    match accounts
        .iter_mut()
        .find(|account| account.standardized_home_path() == home)
    {
        Some(row) => {
            row.merge_from(&preserved);
            preserved = row.clone();
        }
        None => {
            if accounts.iter().any(|account| account.id == preserved.id) {
                preserved.id = Uuid::new_v4();
            }
            accounts.push(preserved.clone());
        }
    }
    store.save(&accounts, Some(&removed))?;
    Ok(preserved)
}

/// The account named by `home`'s `auth.json` alone, or `None` when the file
/// is missing, unreadable or names no account.
fn home_auth_account(home: &Path) -> Option<CodexAccount> {
    let identity = load_identity(home).ok()?;
    if identity.email.is_none() && identity.provider_account_id.is_none() {
        return None;
    }
    Some(candidate_account(
        identity,
        home,
        CodexAccountSource::ManagedByApp,
    ))
}

/// Keep a v0.56.3 provider id when it is the legacy selected workspace. A
/// fresh auth read may report the auth-file default instead; that value must
/// not silently replace the app-owned selection.
fn provider_account_id_after_auth(
    identity: &AuthBackedIdentity,
    existing: Option<&CodexAccount>,
) -> Option<String> {
    if let Some(existing) = existing
        && existing.workspace_account_id.is_none()
        && existing.provider_account_id.is_some()
        && identity
            .provider_account_id
            .as_deref()
            .map(str::trim)
            .is_none_or(|auth_id| {
                existing
                    .normalized_provider_account_id()
                    .is_some_and(|selected_id| selected_id != auth_id.to_lowercase())
            })
    {
        return existing.provider_account_id.clone();
    }
    identity
        .provider_account_id
        .clone()
        .or_else(|| existing.and_then(|account| account.provider_account_id.clone()))
}

fn build_discovered_account(
    matched: Option<&CodexAccount>,
    identity: AuthBackedIdentity,
    home_path: PathBuf,
    source: CodexAccountSource,
    discovered_at: Option<DateTime<Utc>>,
) -> CodexAccount {
    // No readable timestamp on a home we just found is a filesystem oddity;
    // "now" is the only honest fallback for discovery ordering.
    let discovered_at = discovered_at.unwrap_or_else(utc_now);
    let mut discovered = CodexAccount::new(
        matched
            .map(|account| account.id)
            .unwrap_or_else(Uuid::new_v4),
        matched.and_then(|account| account.nickname.clone()),
        identity
            .email
            .clone()
            .or_else(|| matched.and_then(|account| account.email_hint.clone())),
        identity
            .auth_subject
            .clone()
            .or_else(|| matched.and_then(|account| account.auth_subject.clone())),
        provider_account_id_after_auth(&identity, matched),
        home_path,
        source,
        matched
            .map(|account| account.created_at)
            .unwrap_or(discovered_at),
        matched
            .map(|account| account.updated_at.max(discovered_at))
            .unwrap_or(discovered_at),
        matched
            .and_then(|account| account.last_authenticated_at)
            .or(Some(discovered_at)),
    );
    discovered.workspace_account_id =
        matched.and_then(|account| account.workspace_account_id.clone());
    discovered
}

fn directory_timestamp(path: &Path) -> Option<DateTime<Utc>> {
    let auth_path = path.join("auth.json");
    if auth_path.exists()
        && let Ok(metadata) = fs::metadata(&auth_path)
        && let Ok(modified) = metadata.modified()
    {
        return Some(modified.into());
    }
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .map(Into::into)
        .ok()
}

/// Whether `candidate` holds credentials at least as recently refreshed as
/// `incumbent`, so reusing a managed home cannot downgrade a live account to a
/// stale token. When either side's freshness is unknown — unreadable JSON,
/// missing `last_refresh`, or an unrecognized schema — this defaults to
/// `false`: the incumbent is kept rather than clobbered. Clobbering on
/// unknown freshness is how a stale ambient token kills a working account
/// (the failure mode that motivated home reuse in the first place).
fn credentials_are_at_least_as_fresh(candidate: &Path, incumbent: &Path) -> bool {
    let last_refresh = |path: &Path| {
        fs::read_to_string(path)
            .ok()
            .and_then(|json| parse_credentials_json(&json).ok())
            .and_then(|credentials| credentials.last_refresh)
    };
    match (last_refresh(candidate), last_refresh(incumbent)) {
        (Some(candidate), Some(incumbent)) => candidate >= incumbent,
        // Unknown freshness must not destroy a possibly-live incumbent.
        _ => false,
    }
}

fn managed_home_key(path: &Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}

fn acquire_accounts_lock() -> Result<AccountsLockGuard, CodexAccountManagerError> {
    AccountsLockGuard::acquire().map_err(|error| match error {
        AccountsLockError::Busy => CodexAccountManagerError::Message(
            "Another CodexBar process is changing Codex accounts. Try again when it finishes."
                .to_string(),
        ),
        AccountsLockError::Io(error) => CodexAccountManagerError::Io(error),
    })
}

/// `account` as an app-managed account living in `home`.
fn managed_copy_of(account: &CodexAccount, home: PathBuf) -> CodexAccount {
    let now = utc_now();
    let mut copy = CodexAccount::new(
        account.id,
        account.nickname.clone(),
        account.email_hint.clone(),
        account.auth_subject.clone(),
        account.provider_account_id.clone(),
        home,
        CodexAccountSource::ManagedByApp,
        account.created_at,
        now,
        Some(account.last_authenticated_at.unwrap_or(now)),
    );
    copy.workspace_account_id = account.workspace_account_id.clone();
    copy
}

/// Whether `preserved`'s `auth.json` holds exactly `live_contents`.
fn preserved_auth_matches(
    preserved: &CodexAccount,
    live_contents: &str,
) -> Result<bool, CodexAccountManagerError> {
    Ok(
        read_optional_auth(&preserved.codex_home_path.join("auth.json"))?.as_deref()
            == Some(live_contents),
    )
}

/// A reused managed home that can no longer be read as an account is never
/// replaced while it is a refresh destination, or when it cannot be read at all.
const UNREADABLE_HOME: &str = "The managed home for the live Codex account can no longer be read as an account, so nothing was replaced.";

/// Read an auth file, treating a missing file as `None`.
fn read_optional_auth(path: &Path) -> Result<Option<String>, CodexAccountManagerError> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Whether `candidate` is `root` or lies below it. Both paths are resolved
/// through existing ancestors, then compared case-insensitively.
fn path_is_inside(candidate: &Path, root: &Path) -> bool {
    let candidate = comparable_path(candidate);
    let root = comparable_path(root);
    candidate == root || candidate.starts_with(&format!("{root}{}", std::path::MAIN_SEPARATOR))
}

fn comparable_path(path: &Path) -> String {
    let resolved = fs::canonicalize(path)
        .ok()
        .or_else(|| {
            let parent = fs::canonicalize(path.parent()?).ok()?;
            Some(parent.join(path.file_name()?))
        })
        .or_else(|| std::path::absolute(path).ok())
        .unwrap_or_else(|| path.to_path_buf());
    resolved
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_lowercase()
}

fn path_has_children(path: &Path) -> bool {
    if !path.exists() || !path.is_dir() {
        return false;
    }
    fs::read_dir(path)
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

fn timestamp_slug() -> String {
    utc_now().format("%Y%m%d-%H%M%S").to_string()
}

/// `<prefix>-<timestamp>.json` in the auth backups directory, with a counter
/// suffix so a backup from the same second is never overwritten.
fn unused_backup_path(prefix: &str) -> PathBuf {
    let directory = auth_backups_directory();
    let slug = timestamp_slug();
    let mut path = directory.join(format!("{prefix}-{slug}.json"));
    let mut attempt = 1;
    while path.exists() {
        path = directory.join(format!("{prefix}-{slug}-{attempt}.json"));
        attempt += 1;
    }
    path
}

/// Compute the replacement `creator_id` for the target account.
fn updated_creator_id(
    creator_id: Option<&str>,
    previous_account_id: Option<&str>,
    target_account_id: &str,
) -> Option<String> {
    let creator_id = creator_id?.trim();
    if creator_id.is_empty() {
        return None;
    }
    if creator_id == target_account_id || creator_id.ends_with(&format!("__{target_account_id}")) {
        return Some(creator_id.to_string());
    }
    if let Some(previous) = previous_account_id
        && creator_id.contains(previous)
    {
        return Some(creator_id.replace(previous, target_account_id));
    }
    if looks_like_uuid(creator_id) {
        return Some(target_account_id.to_string());
    }
    if let Some((prefix, suffix)) = creator_id.rsplit_once("__")
        && looks_like_uuid(suffix)
    {
        return Some(format!("{prefix}__{target_account_id}"));
    }
    None
}

fn looks_like_uuid(value: &str) -> bool {
    Uuid::parse_str(value.trim()).is_ok()
}

include!("account_manager/tests.rs");
