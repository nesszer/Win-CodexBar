//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/CredentialStorageSection.tsx (62 lines),
//! and revoke_provider_credentials in apps/desktop-tauri/src-tauri/src/commands/provider_detail.rs.
//! Ported: the four storage rows. Each shows the protection state of its file ("missing", "plaintext",
//! "protected: <kind>", "unreadable") with the same mapping as Tauri's get_credential_storage_status.
//! Only status names are read, never file contents.
//! Ported: "Revoke stored credentials" for this provider. It runs the rust/src steps of Tauri's revoke:
//! remove the API key, manual cookie and token accounts, and clear the settings access token. The work
//! runs off the UI thread, then settings are reloaded and the rows are redrawn from disk. Tauri has no
//! confirm step, so there is none here.
use super::*;
use codexbar::core::TokenAccountStore;
use codexbar::secure_file::{self, SecureFileStatus};
use codexbar::settings::{ApiKeys, ManualCookies, Settings};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;

thread_local! {
    // Main-thread state: providers whose revoke is running. A second click waits for the first.
    static REVOKE_INFLIGHT: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
}

/// Removes this provider's app-managed credentials. Missing entries are ignored;
/// I/O errors are collected and returned together. The bool is true when a store
/// held something or clearing failed, so callers invalidate freshness.
/// Runs on the background executor, so it must not touch GPUI state.
fn revoke_stored_credentials(id: ProviderId) -> (bool, Result<(), String>) {
    let cli_name = id.cli_name();
    crate::auto_resume::clear(id);
    let mut failures: Vec<String> = Vec::new();
    let mut store_held_credentials = false;

    let removed_key = ApiKeys::update(|keys| {
        let had_key = keys.keys.contains_key(cli_name);
        keys.remove(cli_name);
        had_key
    });
    match removed_key {
        Err(error) => {
            failures.push(format!("API key: {error}"));
            store_held_credentials = true;
        }
        Ok(had_key) => store_held_credentials |= had_key,
    }

    let removed_cookie = ManualCookies::update(|cookies| {
        let had_cookie = cookies.cookies.contains_key(cli_name);
        cookies.remove(cli_name);
        had_cookie
    });
    match removed_cookie {
        Err(error) => {
            failures.push(format!("Manual cookie: {error}"));
            store_held_credentials = true;
        }
        Ok(had_cookie) => store_held_credentials |= had_cookie,
    }

    let token_store = TokenAccountStore::new();
    let locked = token_store
        .lock()
        .and_then(|accounts| Ok((accounts.load()?, accounts)));
    match locked {
        Ok((mut token_accounts, accounts)) => {
            let removed_accounts = token_accounts.remove(&id);
            if removed_accounts.is_some() {
                store_held_credentials = true;
                if let Err(error) = accounts.save(&token_accounts) {
                    failures.push(format!("Token accounts: {error}"));
                    store_held_credentials = true;
                }
            }
        }
        Err(error) => {
            failures.push(format!("Token accounts: {error}"));
            store_held_credentials = true;
        }
    }

    let _write_guard = Settings::lock_writes();
    let mut settings = Settings::load();
    if settings.management_api_token(id).is_some() {
        store_held_credentials = true;
        settings.set_management_api_token(id, None);
        if let Err(error) = settings.save() {
            failures.push(format!("Access token: {error}"));
        }
    }
    drop(_write_guard);

    let changed = store_held_credentials || !failures.is_empty();
    let result = if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join(" "))
    };
    (changed, result)
}

impl SettingsView {
    /// Starts the revoke for one provider. The rows redraw from disk, so a notify is enough for them.
    fn revoke_stored(&self, cx: &mut Context<Self>, id: ProviderId) {
        let cli_name = id.cli_name();
        if !REVOKE_INFLIGHT.with(|f| f.borrow_mut().insert(cli_name)) {
            return;
        }
        let error_key = format!("credential-revoke:{cli_name}");
        self.prov_error_set(&error_key, None);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { revoke_stored_credentials(id) });
        cx.spawn(async move |this, cx| {
            let (changed, result) = task.await;
            REVOKE_INFLIGHT.with(|f| f.borrow_mut().remove(cli_name));
            // Access tokens may have left settings.json, also when another store
            // failed: resync and reload, as update() does. The app hears about it
            // even when Settings has closed.
            cx.update(|cx| {
                crate::tray::sync(cx);
                crate::settings_changed(cx);
                if changed {
                    crate::credentials_changed(cx, id);
                }
            });
            this.update(cx, |view, cx| {
                view.settings = Settings::load();
                view.prov_error_set(&error_key, result.err());
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(crate) fn prov_credential_storage(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        // Localized status text, matching storageLabel() in the Tauri section.
        let localize = |raw: &str| -> String {
            if let Some(kind) = raw.strip_prefix("protected:") {
                return format!("{} ({kind})", self.t(K::CredentialProtectedPrefix));
            }
            match raw {
                "missing" => self.t(K::CredentialStatusNotCreated).to_string(),
                "plaintext" => self.t(K::CredentialStatusPlaintext).to_string(),
                "unavailable" => self.t(K::CredentialStatusUnavailable).to_string(),
                "unreadable" => self.t(K::CredentialStatusUnreadable).to_string(),
                other => other.to_string(),
            }
        };
        // Raw protection state of one file, as credential_file_status_label() reports it.
        let file_status = |path: Option<PathBuf>| -> String {
            match path {
                None => localize("unavailable"),
                Some(path) => localize(&match secure_file::status(&path) {
                    SecureFileStatus::Missing => "missing".to_string(),
                    SecureFileStatus::Plaintext => "plaintext".to_string(),
                    SecureFileStatus::Protected(kind) => format!("protected:{kind}"),
                    SecureFileStatus::Unreadable(_) => "unreadable".to_string(),
                }),
            }
        };
        // Access tokens live in settings.json, so that file only counts while a token is stored.
        let access_tokens = if ProviderId::all()
            .iter()
            .any(|id| self.settings.management_api_token(*id).is_some())
        {
            file_status(Settings::settings_path())
        } else {
            localize("missing")
        };

        let rows: Vec<(SharedString, String)> = vec![
            (
                self.t(K::CredentialApiKeys),
                file_status(ApiKeys::keys_path()),
            ),
            (
                self.t(K::CredentialManualCookies),
                file_status(ManualCookies::cookies_path()),
            ),
            (
                self.t(K::CredentialTokenAccounts),
                file_status(Some(TokenAccountStore::default_path())),
            ),
            (self.t(K::CredentialAccessTokens), access_tokens),
        ];
        let fields: Vec<AnyElement> = rows
            .into_iter()
            .map(|(label, value)| {
                let value = div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text))
                    .child(SharedString::from(value));
                Self::field(label, None, value.into_any_element())
            })
            .collect();

        // While a revoke runs for this provider the button is drawn dimmed and ignores clicks.
        let busy = REVOKE_INFLIGHT.with(|f| f.borrow().contains(id.cli_name()));
        let revoke = Self::button(
            "credential-revoke",
            self.t(K::CredentialRevokeStored),
            false,
        );
        let revoke = if busy {
            revoke.opacity(0.5)
        } else {
            revoke.on_press(cx.listener(move |this, _, _, cx| this.revoke_stored(cx, id)))
        };
        let error_key = format!("credential-revoke:{}", id.cli_name());
        let mut footer = div().flex().flex_col().gap(px(8.0)).child(revoke);
        if let Some(error) = self.prov_error(&error_key) {
            footer = footer.child(error);
        }

        Self::group(
            Some(self.t(K::CredentialStorageTitle)),
            fields,
            Some(footer.into_any_element()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// Puts the shared settings back when the test ends, also after a failed assert.
    struct Restore(Settings);

    impl Drop for Restore {
        fn drop(&mut self) {
            if let Err(e) = self.0.save() {
                eprintln!("restore settings: {e:#}");
            }
        }
    }

    #[test]
    fn a_revoke_and_a_tray_change_survive_an_overlapping_save() {
        let _guard = crate::view_tests::save_lock();
        crate::view_tests::test_cx();
        let _restore = Restore(Settings::load());
        let id = ProviderId::Vercel;
        let mut keys = ApiKeys::load();
        keys.set(id.cli_name(), "synthetic-key", None);
        keys.save().expect("keys save");
        Settings::update(|s| {
            s.set_management_api_token(id, Some("synthetic-token".to_string()));
            s.tray_panel_keep_height = false;
            s.float_bar_enabled = false;
        })
        .expect("settings save");

        // One writer is between its load and its save while two others start.
        let write_guard = Settings::lock_writes();
        let mut slow = Settings::load();
        slow.tray_panel_keep_height = true;
        let (done, finished) = mpsc::channel();
        let revoke = std::thread::spawn(move || {
            let (_, result) = revoke_stored_credentials(id);
            done.send(()).ok();
            result
        });
        let float_bar =
            std::thread::spawn(|| Settings::update(|s| s.float_bar_enabled = true).map(|_| ()));
        // The API key goes first, so once it is gone the revoke is running. It must
        // then stop at the settings step until the lock is free.
        let deadline = Instant::now() + Duration::from_secs(10);
        while ApiKeys::load().has_key(id.cli_name()) {
            assert!(Instant::now() < deadline, "the revoke never started");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            finished.recv_timeout(Duration::from_millis(500)),
            Err(mpsc::RecvTimeoutError::Timeout),
            "the revoke didn't wait for the settings lock"
        );
        slow.save().expect("settings save");
        drop(write_guard);
        revoke.join().expect("revoke thread").expect("revoke");
        float_bar
            .join()
            .expect("float bar thread")
            .expect("settings save");

        let saved = Settings::load();
        assert!(saved.management_api_token(id).is_none(), "token came back");
        assert!(saved.tray_panel_keep_height, "slow change lost");
        assert!(saved.float_bar_enabled, "float bar change lost");
    }
}
