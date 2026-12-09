#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    /// Write an auth.json carrying a JWT identity for the given account id.
    fn write_auth(home_path: &Path, email: &str, account_id: &str) {
        write_user_auth(home_path, email, account_id, &format!("auth0|{account_id}"));
    }

    fn write_user_auth(home_path: &Path, email: &str, account_id: &str, subject: &str) {
        let payload = serde_json::json!({
            "email": email,
            "sub": subject,
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "team",
                "chatgpt_account_id": account_id,
            },
        });
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).unwrap());
        let auth_payload = serde_json::json!({
            "tokens": {
                "access_token": format!("access-{account_id}"),
                "refresh_token": format!("refresh-{account_id}"),
                "id_token": format!("header.{encoded}.signature"),
                "account_id": account_id,
            },
            "last_refresh": "2026-04-23T00:00:00Z",
        });
        std::fs::write(
            home_path.join("auth.json"),
            serde_json::to_vec_pretty(&auth_payload).unwrap(),
        )
        .unwrap();
    }

    /// Write an auth.json with no `last_refresh` field, so its freshness is
    /// unknown to `credentials_are_at_least_as_fresh`.
    fn write_auth_undated(home_path: &Path, email: &str, account_id: &str) {
        write_auth(home_path, email, account_id);
        let auth_path = home_path.join("auth.json");
        let mut auth: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&auth_path).unwrap()).unwrap();
        auth.as_object_mut()
            .unwrap()
            .remove("last_refresh")
            .unwrap();
        std::fs::write(&auth_path, serde_json::to_vec_pretty(&auth).unwrap()).unwrap();
    }

    fn make_account(home_path: PathBuf, email: &str, account_id: &str) -> CodexAccount {
        CodexAccount::new(
            Uuid::new_v4(),
            None,
            Some(email.to_string()),
            Some(format!("auth0|{account_id}")),
            Some(account_id.to_string()),
            home_path,
            CodexAccountSource::ManagedByApp,
            utc_now(),
            utc_now(),
            Some(utc_now()),
        )
    }

    #[test]
    fn remove_managed_account_removes_duplicate_homes_for_same_provider() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());

        let account_id = "83c5ae92-f5ee-41f8-9528-199110d1d0f9";
        let first_home = root.join("managed-homes").join("first");
        let duplicate_home = root.join("managed-homes").join("duplicate");
        let other_home = root.join("managed-homes").join("other");
        for home in [&first_home, &duplicate_home, &other_home] {
            std::fs::create_dir_all(home).unwrap();
        }
        write_auth(&first_home, "user@example.com", account_id);
        write_auth(&duplicate_home, "user@example.com", account_id);
        write_auth(&other_home, "user@example.com", "different-provider");

        let account = make_account(first_home.clone(), "user@example.com", account_id);
        let manager = CodexAccountManager::new();
        manager
            .remove_managed_files_if_owned(&account, &[])
            .unwrap();

        assert!(!first_home.exists());
        assert!(!duplicate_home.exists());
        assert!(other_home.exists());

        super::super::file_locations::clear_app_support_directory_override();
    }

    /// Save accounts through the real store and read them back, as the
    /// removal command does before it deletes anything.
    fn saved_accounts(accounts: &[CodexAccount]) -> Vec<CodexAccount> {
        let store = super::super::stores::AccountStore::new();
        store.save(accounts, None).unwrap();
        store.load_accounts().unwrap()
    }

    /// Upstream #4342: removing one saved account keeps a managed home that
    /// another saved account still references, and the last reference
    /// releases it.
    #[test]
    fn removal_keeps_a_managed_home_another_saved_account_still_uses() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());
        let account_id = "acct-shared";
        let shared_home = root.join("managed-homes").join("shared");
        std::fs::create_dir_all(&shared_home).unwrap();
        write_auth(&shared_home, "user@example.com", account_id);
        let auth_before = std::fs::read(shared_home.join("auth.json")).unwrap();
        let removed = make_account(shared_home.clone(), "user@example.com", account_id);
        let sibling = make_account(shared_home.clone(), "user@example.com", account_id);
        let saved = saved_accounts(&[removed.clone(), sibling.clone()]);
        assert_eq!(saved.len(), 2);

        let manager = CodexAccountManager::new();
        manager
            .remove_managed_files_if_owned(&removed, &saved)
            .unwrap();
        assert_eq!(
            std::fs::read(shared_home.join("auth.json")).unwrap(),
            auth_before
        );

        let remaining = saved_accounts(std::slice::from_ref(&sibling));
        manager
            .remove_managed_files_if_owned(&sibling, &remaining)
            .unwrap();
        assert!(!shared_home.exists());
        super::super::file_locations::clear_app_support_directory_override();
    }

    /// A duplicate home matching the removed identity is still kept while
    /// another saved account points at it.
    #[test]
    fn removal_keeps_a_matching_duplicate_home_another_saved_account_uses() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());
        let account_id = "acct-duplicate";
        let removed_home = root.join("managed-homes").join("removed");
        let kept_home = root.join("managed-homes").join("kept");
        for home in [&removed_home, &kept_home] {
            std::fs::create_dir_all(home).unwrap();
            write_auth(home, "user@example.com", account_id);
        }
        let removed = make_account(removed_home.clone(), "user@example.com", account_id);
        let kept = make_account(kept_home.clone(), "user@example.com", account_id);
        let saved = saved_accounts(&[removed.clone(), kept]);

        CodexAccountManager::new()
            .remove_managed_files_if_owned(&removed, &saved)
            .unwrap();
        assert!(!removed_home.exists());
        assert!(kept_home.join("auth.json").exists());
        super::super::file_locations::clear_app_support_directory_override();
    }

    #[test]
    fn shared_team_users_keep_separate_discovery_and_managed_homes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());
        let first_home = root.join("managed-homes").join("first");
        let second_home = root.join("managed-homes").join("second");
        let ambient_home = root.join("ambient");
        for home in [&first_home, &second_home, &ambient_home] {
            std::fs::create_dir_all(home).unwrap();
        }
        write_user_auth(&first_home, "a@x.test", "shared-team", "user-a");
        write_user_auth(&second_home, "b@x.test", "shared-team", "user-b");
        write_user_auth(&ambient_home, "a@x.test", "shared-team", "user-a");
        let second_auth = std::fs::read(second_home.join("auth.json")).unwrap();
        let mut first = make_account(first_home.clone(), "a@x.test", "shared-team");
        first.auth_subject = Some("user-a".into());
        let manager = CodexAccountManager::new();
        let discovered = manager
            .discover_managed_accounts(std::slice::from_ref(&first))
            .unwrap();
        assert_eq!(discovered.len(), 2);
        let second = discovered
            .iter()
            .find(|a| a.codex_home_path == second_home)
            .unwrap();
        assert_ne!(second.id, first.id);
        assert!(!first.matches(second));

        let mut ambient = first.clone();
        ambient.codex_home_path = ambient_home;
        manager.remove_managed_files_if_owned(&first, &[]).unwrap();
        assert!(!first_home.exists());
        assert!(second_home.exists());
        let materialized = manager.materialize_as_managed(&ambient).unwrap();
        assert_ne!(materialized.codex_home_path, second_home);
        assert_eq!(
            std::fs::read(second_home.join("auth.json")).unwrap(),
            second_auth
        );
        assert_eq!(managed_home_count(root), 2);
        super::super::file_locations::clear_app_support_directory_override();
    }

    /// Write an auth.json whose credentials carry an explicit refresh time.
    fn write_auth_refreshed_at(
        home_path: &Path,
        email: &str,
        account_id: &str,
        last_refresh: &str,
    ) {
        write_auth(home_path, email, account_id);
        let auth_path = home_path.join("auth.json");
        let mut auth: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&auth_path).unwrap()).unwrap();
        auth["last_refresh"] = serde_json::Value::String(last_refresh.to_string());
        std::fs::write(&auth_path, serde_json::to_vec_pretty(&auth).unwrap()).unwrap();
    }

    fn managed_home_count(root: &Path) -> usize {
        std::fs::read_dir(root.join("managed-homes"))
            .map(|entries| entries.filter_map(Result::ok).count())
            .unwrap_or(0)
    }

    #[test]
    fn materialize_reuses_the_existing_home_for_the_same_account() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());

        let account_id = "b3f1c0de-0000-4000-8000-00000000cafe";
        let ambient_home = root.join("ambient");
        let existing_home = root.join("managed-homes").join("existing");
        for home in [&ambient_home, &existing_home] {
            std::fs::create_dir_all(home).unwrap();
        }
        write_auth(&ambient_home, "user@example.com", account_id);
        write_auth(&existing_home, "user@example.com", account_id);

        let ambient = make_account(ambient_home, "user@example.com", account_id);
        let manager = CodexAccountManager::new();

        // Repeated switches must not leave a trail of duplicate homes.
        let first = manager.materialize_as_managed(&ambient).unwrap();
        let second = manager.materialize_as_managed(&ambient).unwrap();

        assert_eq!(first.codex_home_path, existing_home);
        assert_eq!(second.codex_home_path, existing_home);
        assert_eq!(managed_home_count(root), 1);

        super::super::file_locations::clear_app_support_directory_override();
    }

    #[test]
    fn materialize_creates_a_home_when_no_managed_copy_matches() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());

        let ambient_home = root.join("ambient");
        let unrelated_home = root.join("managed-homes").join("unrelated");
        for home in [&ambient_home, &unrelated_home] {
            std::fs::create_dir_all(home).unwrap();
        }
        write_auth(&ambient_home, "user@example.com", "account-one");
        write_auth(&unrelated_home, "other@example.com", "account-two");

        let ambient = make_account(ambient_home, "user@example.com", "account-one");
        let materialized = CodexAccountManager::new()
            .materialize_as_managed(&ambient)
            .unwrap();

        assert_ne!(materialized.codex_home_path, unrelated_home);
        assert!(materialized.codex_home_path.join("auth.json").exists());
        assert_eq!(managed_home_count(root), 2);

        super::super::file_locations::clear_app_support_directory_override();
    }

    #[test]
    fn materialize_does_not_overwrite_newer_managed_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());

        let account_id = "0ff1ce00-0000-4000-8000-0000000000aa";
        let ambient_home = root.join("ambient");
        let existing_home = root.join("managed-homes").join("existing");
        for home in [&ambient_home, &existing_home] {
            std::fs::create_dir_all(home).unwrap();
        }
        // The ambient file is the stale one here: expired, left behind by an
        // earlier session. Reuse must not copy it over live credentials.
        write_auth_refreshed_at(
            &ambient_home,
            "user@example.com",
            account_id,
            "2026-01-01T00:00:00Z",
        );
        write_auth_refreshed_at(
            &existing_home,
            "user@example.com",
            account_id,
            "2026-06-01T00:00:00Z",
        );
        let preserved = std::fs::read(existing_home.join("auth.json")).unwrap();

        let ambient = make_account(ambient_home, "user@example.com", account_id);
        let materialized = CodexAccountManager::new()
            .materialize_as_managed(&ambient)
            .unwrap();

        assert_eq!(materialized.codex_home_path, existing_home);
        assert_eq!(
            std::fs::read(existing_home.join("auth.json")).unwrap(),
            preserved
        );

        super::super::file_locations::clear_app_support_directory_override();
    }

    #[test]
    fn materialize_does_not_clobber_when_freshness_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());

        let account_id = "0ff1ce00-0000-4000-8000-0000000000bb";
        let ambient_home = root.join("ambient");
        let existing_home = root.join("managed-homes").join("existing");
        for home in [&ambient_home, &existing_home] {
            std::fs::create_dir_all(home).unwrap();
        }
        // Neither file carries a `last_refresh`: freshness is unknown on both
        // sides. The incumbent managed credentials must survive untouched.
        write_auth_undated(&ambient_home, "user@example.com", account_id);
        write_auth_undated(&existing_home, "user@example.com", account_id);
        let preserved = std::fs::read(existing_home.join("auth.json")).unwrap();

        let ambient = make_account(ambient_home, "user@example.com", account_id);
        let materialized = CodexAccountManager::new()
            .materialize_as_managed(&ambient)
            .unwrap();

        assert_eq!(materialized.codex_home_path, existing_home);
        assert_eq!(
            std::fs::read(existing_home.join("auth.json")).unwrap(),
            preserved
        );

        super::super::file_locations::clear_app_support_directory_override();
    }

    #[test]
    fn freshness_unknown_when_both_files_are_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let candidate = dir.path().join("candidate").join("auth.json");
        let incumbent = dir.path().join("incumbent").join("auth.json");
        std::fs::create_dir_all(candidate.parent().unwrap()).unwrap();
        std::fs::create_dir_all(incumbent.parent().unwrap()).unwrap();
        std::fs::write(&candidate, b"{not json").unwrap();
        std::fs::write(&incumbent, b"{not json either").unwrap();

        // Unknown freshness must keep the incumbent, never clobber it.
        assert!(!super::credentials_are_at_least_as_fresh(
            &candidate, &incumbent
        ));
    }

    #[test]
    fn freshness_unknown_when_last_refresh_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let candidate = dir.path().join("candidate").join("auth.json");
        let incumbent = dir.path().join("incumbent").join("auth.json");
        std::fs::create_dir_all(candidate.parent().unwrap()).unwrap();
        std::fs::create_dir_all(incumbent.parent().unwrap()).unwrap();
        write_auth_undated(candidate.parent().unwrap(), "user@example.com", "cafe");
        write_auth_undated(incumbent.parent().unwrap(), "user@example.com", "cafe");

        assert!(!super::credentials_are_at_least_as_fresh(
            &candidate, &incumbent
        ));
    }

    #[test]
    fn materialize_reuses_the_lowest_keyed_matching_home() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());

        let account_id = "0ff1ce00-0000-4000-8000-0000000000dd";
        let ambient_home = root.join("ambient");
        let newer_home = root.join("managed-homes").join("aaa-newer");
        let older_home = root.join("managed-homes").join("zzz-older");
        for home in [&ambient_home, &newer_home, &older_home] {
            std::fs::create_dir_all(home).unwrap();
        }
        // Two managed homes for one account: the lowest-keyed ("aaa-newer")
        // holds the fresher credentials. Reuse must pick it, and the ambient
        // copy (older) must not downgrade it.
        write_auth_refreshed_at(
            &ambient_home,
            "user@example.com",
            account_id,
            "2026-03-01T00:00:00Z",
        );
        write_auth_refreshed_at(
            &newer_home,
            "user@example.com",
            account_id,
            "2026-06-01T00:00:00Z",
        );
        write_auth_refreshed_at(
            &older_home,
            "user@example.com",
            account_id,
            "2026-01-01T00:00:00Z",
        );

        let ambient = make_account(ambient_home, "user@example.com", account_id);
        let materialized = CodexAccountManager::new()
            .materialize_as_managed(&ambient)
            .unwrap();

        assert_eq!(materialized.codex_home_path, newer_home);
        let reused: serde_json::Value =
            serde_json::from_slice(&std::fs::read(newer_home.join("auth.json")).unwrap())
                .unwrap();
        assert_eq!(reused["last_refresh"], "2026-06-01T00:00:00Z");

        super::super::file_locations::clear_app_support_directory_override();
    }

    #[test]
    fn removing_stale_account_preserves_replacement_credentials() {
        let dir = tempfile::tempdir().unwrap();
        super::super::file_locations::with_app_support_directory(dir.path().to_path_buf());
        let home = dir.path().join("managed-homes/replaced");
        std::fs::create_dir_all(&home).unwrap();
        let stale = make_account(home.clone(), "old@example.com", "old-id");
        write_auth(&home, "new@example.com", "new-id");
        let before = std::fs::read(home.join("auth.json")).unwrap();
        assert!(
            CodexAccountManager::new()
                .remove_managed_files_if_owned(&stale, &[])
                .is_err()
        );
        assert_eq!(std::fs::read(home.join("auth.json")).unwrap(), before);
        super::super::file_locations::clear_app_support_directory_override();
    }

    #[test]
    fn same_identity_switch_preserves_auth_and_has_no_session_restore() {
        let dir = tempfile::tempdir().unwrap();
        let ambient = dir.path().join("ambient");
        let saved = dir.path().join("managed-homes/saved");
        let session = dir.path().join("session");
        for path in [&ambient, &saved, &session] {
            fs::create_dir_all(path).unwrap();
        }
        write_auth(&ambient, "same@example.com", "same-id");
        write_auth(&saved, "same@example.com", "same-id");
        fs::write(session.join("Preferences"), "current-session").unwrap();
        let auth_before = fs::read(ambient.join("auth.json")).unwrap();
        super::super::file_locations::with_app_support_directory(dir.path().to_path_buf());
        super::super::file_locations::with_ambient_codex_home(ambient.clone());
        super::super::file_locations::with_codex_desktop_session_root(session.clone());
        for home in [ambient.clone(), saved] {
            let target = make_account(home, "same@example.com", "same-id");
            let result = CodexAccountManager::new()
                .switch_active_account(&target, &[])
                .unwrap();
            assert!(result.backup_path.is_none());
            assert!(result.materialized_account.is_none());
            assert!(result.desktop_session_backup_path.is_none());
            assert!(result.desktop_session_restore_path.is_none());
            assert_eq!(fs::read(ambient.join("auth.json")).unwrap(), auth_before);
            assert_eq!(
                fs::read_to_string(session.join("Preferences")).unwrap(),
                "current-session"
            );
        }
        super::super::file_locations::clear_app_support_directory_override();
        super::super::file_locations::clear_ambient_codex_home_override();
        super::super::file_locations::clear_codex_desktop_session_root_override();
    }

    #[test]
    fn switch_waits_for_credential_refresh_before_materializing_outgoing_auth() {
        let dir = tempfile::tempdir().unwrap();
        let ambient = dir.path().join("ambient");
        let saved = dir.path().join("managed-homes/target");
        fs::create_dir_all(&ambient).unwrap();
        fs::create_dir_all(&saved).unwrap();
        write_auth(&ambient, "old@example.com", "old-id");
        write_auth(&saved, "new@example.com", "new-id");
        let refresh_guard = super::super::CREDENTIAL_OPERATIONS.blocking_read();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let root = dir.path().to_path_buf();
        let worker_ambient = ambient.clone();
        let worker = std::thread::spawn(move || {
            super::super::file_locations::with_app_support_directory(root.clone());
            super::super::file_locations::with_ambient_codex_home(worker_ambient);
            super::super::file_locations::with_codex_desktop_session_root(root.join("session"));
            let target = make_account(saved, "new@example.com", "new-id");
            ready_tx.send(()).unwrap();
            let result = CodexAccountManager::new().switch_active_account(&target, &[]);
            done_tx.send(result).unwrap();
        });
        ready_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            done_rx.recv_timeout(Duration::from_millis(100)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        let mut refreshed: serde_json::Value =
            serde_json::from_slice(&fs::read(ambient.join("auth.json")).unwrap()).unwrap();
        refreshed["tokens"]["access_token"] = serde_json::json!("rotated-old-token");
        fs::write(
            ambient.join("auth.json"),
            serde_json::to_vec(&refreshed).unwrap(),
        )
        .unwrap();
        drop(refresh_guard);
        let result = done_rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        worker.join().unwrap();
        let materialized = result.materialized_account.unwrap();
        let outgoing: serde_json::Value = serde_json::from_slice(
            &fs::read(materialized.codex_home_path.join("auth.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(outgoing["tokens"]["access_token"], "rotated-old-token");
        assert_eq!(
            load_identity(&ambient)
                .unwrap()
                .provider_account_id
                .as_deref(),
            Some("new-id")
        );
    }

    #[test]
    fn switch_active_account_updates_global_state_creator_id() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        super::super::file_locations::with_app_support_directory(root.to_path_buf());

        let old_account_id = "1ea93d04-5c50-42e3-857b-3db850785967";
        let new_account_id = "83c5ae92-f5ee-41f8-9528-199110d1d0f9";

        let ambient_home = root.join(".codex");
        let target_home = root.join("managed-homes").join("target");
        let desktop_session_root = root.join("package-session");

        std::fs::create_dir_all(&ambient_home).unwrap();
        std::fs::create_dir_all(&target_home).unwrap();
        std::fs::create_dir_all(&desktop_session_root).unwrap();

        write_auth(&ambient_home, "old@example.com", old_account_id);
        write_auth(&target_home, "new@example.com", new_account_id);
        let target_session_dir = target_home.join("desktop-session").join("Network");
        std::fs::create_dir_all(&target_session_dir).unwrap();
        std::fs::write(target_session_dir.join("Cookies"), "cookie-data").unwrap();

        let global_state = serde_json::json!({
            "electron-persisted-atom-state": {
                "environment": {
                    "creator_id": format!("user-e9H3MsspGTF7UZJ8uaXuML55__{old_account_id}"),
                }
            }
        });
        for file_name in [".codex-global-state.json", ".codex-global-state.json.bak"] {
            std::fs::write(
                ambient_home.join(file_name),
                serde_json::to_vec_pretty(&global_state).unwrap(),
            )
            .unwrap();
        }

        super::super::file_locations::with_ambient_codex_home(ambient_home.clone());
        super::super::file_locations::with_codex_desktop_session_root(desktop_session_root.clone());

        let manager = CodexAccountManager::new();
        let target_account = make_account(target_home.clone(), "new@example.com", new_account_id);
        let result = manager
            .switch_active_account(&target_account, std::slice::from_ref(&target_account))
            .unwrap();

        let ambient_auth: serde_json::Value =
            serde_json::from_slice(&std::fs::read(ambient_home.join("auth.json")).unwrap())
                .unwrap();
        assert_eq!(ambient_auth["tokens"]["account_id"], new_account_id);
        assert_eq!(
            result
                .ambient_account
                .unwrap()
                .provider_account_id
                .as_deref(),
            Some(new_account_id)
        );
        let materialized = result.materialized_account.unwrap();
        assert_eq!(
            materialized.provider_account_id.as_deref(),
            Some(old_account_id)
        );
        assert_eq!(
            result.desktop_session_backup_path.unwrap(),
            materialized.codex_home_path.join("desktop-session")
        );
        assert_eq!(
            result.desktop_session_restore_path.unwrap(),
            target_home.join("desktop-session")
        );
        assert!(result.desktop_session_restore_exists);

        let backup_files: Vec<PathBuf> = std::fs::read_dir(root.join("auth-backups"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("ambient-auth-")
            })
            .collect();
        assert_eq!(backup_files.len(), 1);
        let backup: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&backup_files[0]).unwrap()).unwrap();
        assert_eq!(backup["tokens"]["account_id"], old_account_id);

        for file_name in [".codex-global-state.json", ".codex-global-state.json.bak"] {
            let payload: serde_json::Value =
                serde_json::from_slice(&std::fs::read(ambient_home.join(file_name)).unwrap())
                    .unwrap();
            let creator_id = payload["electron-persisted-atom-state"]["environment"]["creator_id"]
                .as_str()
                .unwrap();
            assert_eq!(
                creator_id,
                format!("user-e9H3MsspGTF7UZJ8uaXuML55__{new_account_id}")
            );
        }

        super::super::file_locations::clear_app_support_directory_override();
        super::super::file_locations::clear_ambient_codex_home_override();
        super::super::file_locations::clear_codex_desktop_session_root_override();
    }

    /// Temp app support root and ambient home, set as thread-local overrides.
    fn promote_fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        super::super::file_locations::with_app_support_directory(root.clone());
        let ambient = root.join("ambient-codex");
        std::fs::create_dir_all(&ambient).unwrap();
        super::super::file_locations::with_ambient_codex_home(ambient.clone());
        (dir, root, ambient)
    }

    fn clear_promote_fixture() {
        super::super::file_locations::clear_app_support_directory_override();
        super::super::file_locations::clear_ambient_codex_home_override();
    }

    /// A managed home under the temp root holding `account_id`'s credentials.
    fn managed_target(root: &Path, email: &str, account_id: &str) -> CodexAccount {
        let home = root.join("managed-homes").join(account_id);
        std::fs::create_dir_all(&home).unwrap();
        write_auth(&home, email, account_id);
        make_account(home, email, account_id)
    }

    #[test]
    fn accounts_lock_reports_busy_while_another_handle_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        super::super::file_locations::with_app_support_directory(dir.path().to_path_buf());
        let held = super::super::accounts_lock::AccountsLockGuard::acquire().unwrap();
        let busy = super::super::accounts_lock::AccountsLockGuard::acquire();
        assert!(matches!(
            busy,
            Err(super::super::accounts_lock::AccountsLockError::Busy)
        ));
        drop(held);
        assert!(super::super::accounts_lock::AccountsLockGuard::acquire().is_ok());
        clear_promote_fixture();
    }

    #[test]
    fn switch_active_account_reports_busy_while_accounts_lock_is_held() {
        let (_dir, root, ambient) = promote_fixture();
        let target = managed_target(&root, "target@example.com", "acct-switch-busy");
        let held = super::super::accounts_lock::AccountsLockGuard::acquire().unwrap();

        let error = CodexAccountManager::new()
            .switch_active_account(&target, &[])
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("Another CodexBar process is changing Codex accounts")
        );
        assert!(!ambient.join("auth.json").exists());
        drop(held);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_is_a_no_op_when_live_already_matches_target() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "same@example.com", "acct-same");
        let target = managed_target(&root, "same@example.com", "acct-same");
        let before = std::fs::read(ambient.join("auth.json")).unwrap();

        let result = CodexAccountManager::new()
            .promote_account(&target, &[])
            .unwrap();

        assert!(result.materialized_account.is_none());
        assert_eq!(std::fs::read(ambient.join("auth.json")).unwrap(), before);
        // Only the target's own managed home exists; nothing was preserved.
        assert_eq!(
            std::fs::read_dir(root.join("managed-homes")).unwrap().count(),
            1
        );
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_preserves_live_account_and_installs_target() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_bytes = std::fs::read(ambient.join("auth.json")).unwrap();
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_bytes = std::fs::read(target.codex_home_path.join("auth.json")).unwrap();

        let result = CodexAccountManager::new()
            .promote_account(&target, &[])
            .unwrap();

        assert_eq!(std::fs::read(ambient.join("auth.json")).unwrap(), target_bytes);
        assert_eq!(
            load_identity(&ambient).unwrap().provider_account_id.as_deref(),
            Some("acct-target")
        );
        let preserved = result
            .materialized_account
            .expect("the displaced live account is preserved");
        assert_ne!(preserved.codex_home_path, target.codex_home_path);
        assert_eq!(
            std::fs::read(preserved.codex_home_path.join("auth.json")).unwrap(),
            live_bytes
        );
        assert_eq!(
            std::fs::read(target.codex_home_path.join("auth.json")).unwrap(),
            target_bytes
        );
        assert_eq!(
            load_identity(&preserved.codex_home_path)
                .unwrap()
                .provider_account_id
                .as_deref(),
            Some("acct-live")
        );
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_aborts_when_target_auth_changes_mid_transaction() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = std::fs::read(ambient.join("auth.json")).unwrap();
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_home = target.codex_home_path.clone();

        let error = CodexAccountManager::new()
            .promote_account_with_recheck_hook(&target, &[], || {
                write_auth(&target_home, "target@example.com", "acct-target-rotated");
            })
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("changed while it was being promoted")
        );
        assert_eq!(std::fs::read(ambient.join("auth.json")).unwrap(), live_before);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_live_home_inside_managed_homes() {
        let (_dir, root, _ambient) = promote_fixture();
        let inside = root.join("managed-homes").join("live-inside");
        std::fs::create_dir_all(&inside).unwrap();
        write_auth(&inside, "live@example.com", "acct-live");
        super::super::file_locations::with_ambient_codex_home(inside.clone());
        let target = managed_target(&root, "target@example.com", "acct-target");

        let error = CodexAccountManager::new()
            .promote_account(&target, &[])
            .unwrap_err();

        assert!(error.to_string().contains("app-managed homes directory"));
        assert_eq!(
            load_identity(&inside).unwrap().provider_account_id.as_deref(),
            Some("acct-live")
        );
        clear_promote_fixture();
    }

    fn auth_bytes(home: &Path) -> Vec<u8> {
        std::fs::read(home.join("auth.json")).unwrap()
    }

    #[test]
    fn promote_account_reports_busy_while_accounts_lock_is_held() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let target = managed_target(&root, "target@example.com", "acct-target");
        let held = super::super::accounts_lock::AccountsLockGuard::acquire().unwrap();

        let error = CodexAccountManager::new()
            .promote_account(&target, &[])
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("Another CodexBar process is changing Codex accounts")
        );
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(managed_home_count(&root), 1);
        drop(held);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_overwrites_reused_managed_home_with_live_snapshot() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth_undated(&ambient, "live@example.com", "acct-live");
        let live_bytes = auth_bytes(&ambient);
        // Same identity, a different refresh token and no `last_refresh`:
        // the freshness check alone would keep this stale copy.
        let reused = root.join("managed-homes").join("live-old");
        std::fs::create_dir_all(&reused).unwrap();
        write_auth_undated(&reused, "live@example.com", "acct-live");
        let mut stale: serde_json::Value = serde_json::from_slice(&auth_bytes(&reused)).unwrap();
        stale["tokens"]["refresh_token"] = serde_json::Value::from("refresh-stale-managed");
        std::fs::write(
            reused.join("auth.json"),
            serde_json::to_vec_pretty(&stale).unwrap(),
        )
        .unwrap();
        assert_ne!(auth_bytes(&reused), live_bytes);
        let reused_before = auth_bytes(&reused);
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_bytes = auth_bytes(&target.codex_home_path);

        let result = CodexAccountManager::new()
            .promote_account(&target, &[])
            .unwrap();

        let preserved = result
            .materialized_account
            .expect("the displaced live account is preserved");
        assert_eq!(
            managed_home_key(&preserved.codex_home_path),
            managed_home_key(&reused)
        );
        assert_eq!(auth_bytes(&reused), live_bytes);
        assert_eq!(auth_bytes(&ambient), target_bytes);
        // The bytes the reused home held are kept in a backup first.
        let backup = result
            .replaced_managed_auth_backup
            .expect("the replaced managed auth is backed up");
        assert_eq!(
            managed_home_key(backup.parent().unwrap()),
            managed_home_key(&root.join("auth-backups"))
        );
        assert!(
            backup
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("managed-auth-")
        );
        assert_eq!(std::fs::read(&backup).unwrap(), reused_before);
        clear_promote_fixture();
    }

    /// Auth whose id token names an email only, no workspace.
    fn write_email_only_auth(home_path: &Path, email: &str) {
        let payload = serde_json::json!({ "email": email, "sub": "auth0|email-only" });
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).unwrap());
        let auth_payload = serde_json::json!({
            "tokens": {
                "access_token": "access-email-only",
                "refresh_token": "refresh-email-only",
                "id_token": format!("header.{encoded}.signature"),
            },
            "last_refresh": "2026-04-23T00:00:00Z",
        });
        std::fs::write(
            home_path.join("auth.json"),
            serde_json::to_vec_pretty(&auth_payload).unwrap(),
        )
        .unwrap();
    }

    /// Upstream planner rule: a legacy saved row (no workspace) matched only by
    /// email must not repair onto a home that readably holds another account.
    fn assert_legacy_email_repair_rejects_divergent_home(live_has_account_id: bool) {
        let (_dir, root, ambient) = promote_fixture();
        if live_has_account_id {
            write_auth(&ambient, "alpha@example.com", "acct-alpha");
        } else {
            write_email_only_auth(&ambient, "alpha@example.com");
        }
        let live_before = auth_bytes(&ambient);
        let divergent = root.join("managed-homes").join("legacy-alpha");
        std::fs::create_dir_all(&divergent).unwrap();
        write_auth(&divergent, "alpha@example.com", "acct-gamma");
        let divergent_before = auth_bytes(&divergent);
        let legacy = CodexAccount::new(
            Uuid::new_v4(),
            None,
            Some("alpha@example.com".to_string()),
            Some("auth0|legacy-alpha".to_string()),
            None,
            divergent.clone(),
            CodexAccountSource::ManagedByApp,
            utc_now(),
            utc_now(),
            Some(utc_now()),
        );
        let target = managed_target(&root, "beta@example.com", "acct-beta");
        let target_before = auth_bytes(&target.codex_home_path);

        let error = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&legacy))
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("saved home for the live Codex account now holds a different account"),
            "{error}"
        );
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&divergent), divergent_before);
        assert_eq!(auth_bytes(&target.codex_home_path), target_before);
        assert_eq!(managed_home_count(&root), 2);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_legacy_email_repair_when_home_holds_another_account() {
        assert_legacy_email_repair_rejects_divergent_home(true);
    }

    #[test]
    fn promote_account_rejects_legacy_email_repair_when_live_has_no_account_id() {
        assert_legacy_email_repair_rejects_divergent_home(false);
    }

    #[test]
    fn promote_account_rejects_reused_home_that_changes_identity_before_write() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let reused = root.join("managed-homes").join("live-old");
        std::fs::create_dir_all(&reused).unwrap();
        write_auth(&reused, "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_before = auth_bytes(&target.codex_home_path);
        let hook_home = reused.clone();
        let saved = make_account(reused.clone(), "live@example.com", "acct-live");
        super::super::stores::AccountStore::new()
            .save(std::slice::from_ref(&saved), None)
            .unwrap();
        let accounts_before = std::fs::read(super::super::file_locations::accounts_file()).unwrap();

        let error = CodexAccountManager::new()
            .promote_account_with_hooks(
                &target,
                std::slice::from_ref(&saved),
                move || write_auth(&hook_home, "other@example.com", "acct-other"),
                || {},
                || {},
            )
            .unwrap_err();

        assert!(
            error.to_string().contains("changed to a different account"),
            "{error}"
        );
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&target.codex_home_path), target_before);
        // The foreign account stays in place: nothing was backed up or written.
        assert!(String::from_utf8_lossy(&auth_bytes(&reused)).contains("acct-other"));
        let backups = std::fs::read_dir(root.join("auth-backups"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(backups, 0);
        assert_eq!(managed_home_count(&root), 2);
        assert_eq!(
            std::fs::read(super::super::file_locations::accounts_file()).unwrap(),
            accounts_before
        );
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_reused_home_that_becomes_unreadable_before_write() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let reused = root.join("managed-homes").join("live-old");
        std::fs::create_dir_all(&reused).unwrap();
        write_auth(&reused, "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_before = auth_bytes(&target.codex_home_path);
        let hook_home = reused.clone();
        let saved = make_account(reused.clone(), "live@example.com", "acct-live");
        super::super::stores::AccountStore::new()
            .save(std::slice::from_ref(&saved), None)
            .unwrap();
        let accounts_before = std::fs::read(super::super::file_locations::accounts_file()).unwrap();

        let error = CodexAccountManager::new()
            .promote_account_with_hooks(
                &target,
                std::slice::from_ref(&saved),
                move || std::fs::write(hook_home.join("auth.json"), b"not json").unwrap(),
                || {},
                || {},
            )
            .unwrap_err();

        assert!(
            error.to_string().contains("can no longer be read as an account"),
            "{error}"
        );
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&target.codex_home_path), target_before);
        assert_eq!(auth_bytes(&reused), b"not json");
        let backups = std::fs::read_dir(root.join("auth-backups"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(backups, 0);
        assert_eq!(
            std::fs::read(super::super::file_locations::accounts_file()).unwrap(),
            accounts_before
        );
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_refresh_home_whose_auth_is_deleted_before_write() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let reused = root.join("managed-homes").join("live-old");
        std::fs::create_dir_all(&reused).unwrap();
        write_auth(&reused, "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_before = auth_bytes(&target.codex_home_path);
        let hook_home = reused.clone();
        let saved = make_account(reused.clone(), "live@example.com", "acct-live");
        super::super::stores::AccountStore::new()
            .save(std::slice::from_ref(&saved), None)
            .unwrap();
        let accounts_before = std::fs::read(super::super::file_locations::accounts_file()).unwrap();

        let error = CodexAccountManager::new()
            .promote_account_with_hooks(
                &target,
                std::slice::from_ref(&saved),
                move || std::fs::remove_file(hook_home.join("auth.json")).unwrap(),
                || {},
                || {},
            )
            .unwrap_err();

        assert!(
            error.to_string().contains("can no longer be read as an account"),
            "{error}"
        );
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&target.codex_home_path), target_before);
        assert!(!reused.join("auth.json").exists());
        let backups = std::fs::read_dir(root.join("auth-backups"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(backups, 0);
        assert_eq!(
            std::fs::read(super::super::file_locations::accounts_file()).unwrap(),
            accounts_before
        );
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_reused_home_whose_auth_cannot_be_read_before_write() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let reused = root.join("managed-homes").join("live-old");
        std::fs::create_dir_all(&reused).unwrap();
        write_auth(&reused, "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_before = auth_bytes(&target.codex_home_path);
        let hook_home = reused.clone();
        let saved = make_account(reused.clone(), "live@example.com", "acct-live");
        super::super::stores::AccountStore::new()
            .save(std::slice::from_ref(&saved), None)
            .unwrap();
        let accounts_before = std::fs::read(super::super::file_locations::accounts_file()).unwrap();

        let error = CodexAccountManager::new()
            .promote_account_with_hooks(
                &target,
                std::slice::from_ref(&saved),
                move || {
                    // A directory where auth.json was: a read fails, not NotFound.
                    std::fs::remove_file(hook_home.join("auth.json")).unwrap();
                    std::fs::create_dir(hook_home.join("auth.json")).unwrap();
                },
                || {},
                || {},
            )
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("can no longer be read as an account"),
            "{error}"
        );
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&target.codex_home_path), target_before);
        assert!(reused.join("auth.json").is_dir());
        let backups = std::fs::read_dir(root.join("auth-backups"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(backups, 0);
        assert_eq!(
            std::fs::read(super::super::file_locations::accounts_file()).unwrap(),
            accounts_before
        );
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_written_copy_that_changes_before_readback() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth_undated(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        // Same identity with a stale refresh token: the home is a refresh
        // destination, so its previous bytes are backed up before the write.
        let reused = root.join("managed-homes").join("live-old");
        std::fs::create_dir_all(&reused).unwrap();
        write_auth_undated(&reused, "live@example.com", "acct-live");
        let mut stale: serde_json::Value = serde_json::from_slice(&auth_bytes(&reused)).unwrap();
        stale["tokens"]["refresh_token"] = serde_json::Value::from("refresh-stale-managed");
        std::fs::write(
            reused.join("auth.json"),
            serde_json::to_vec_pretty(&stale).unwrap(),
        )
        .unwrap();
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_before = auth_bytes(&target.codex_home_path);
        let saved = make_account(reused.clone(), "live@example.com", "acct-live");
        super::super::stores::AccountStore::new()
            .save(std::slice::from_ref(&saved), None)
            .unwrap();
        let accounts_before = std::fs::read(super::super::file_locations::accounts_file()).unwrap();
        let hook_home = reused.clone();

        let error = CodexAccountManager::new()
            .promote_account_with_hooks(
                &target,
                std::slice::from_ref(&saved),
                || {},
                // A concurrent writer changes the copy after it is written.
                move || std::fs::write(hook_home.join("auth.json"), b"tampered").unwrap(),
                || {},
            )
            .unwrap_err();

        let message = error.to_string();
        assert!(
            message.contains("does not match the live auth.json"),
            "{message}"
        );
        assert!(message.contains("live-old"), "{message}");
        assert!(message.contains("backed up in"), "{message}");
        assert!(!message.contains(".."), "{message}");
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&target.codex_home_path), target_before);
        assert_eq!(
            std::fs::read(super::super::file_locations::accounts_file()).unwrap(),
            accounts_before
        );
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_repairs_a_saved_home_whose_auth_is_unreadable() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let saved_home = root.join("managed-homes").join("saved-live");
        std::fs::create_dir_all(&saved_home).unwrap();
        std::fs::write(saved_home.join("auth.json"), b"not json").unwrap();
        let saved_record = make_account(saved_home.clone(), "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");

        let result = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&saved_record))
            .unwrap();

        let preserved = result
            .materialized_account
            .expect("the displaced live account is preserved");
        assert_eq!(
            managed_home_key(&preserved.codex_home_path),
            managed_home_key(&saved_home)
        );
        assert_eq!(auth_bytes(&saved_home), live_before);
        let backup = result
            .replaced_managed_auth_backup
            .expect("the unreadable auth is backed up");
        assert_eq!(std::fs::read(&backup).unwrap(), b"not json");
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_repairs_a_saved_home_whose_auth_has_no_identity() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let saved_home = root.join("managed-homes").join("saved-live");
        std::fs::create_dir_all(&saved_home).unwrap();
        std::fs::write(saved_home.join("auth.json"), br#"{"tokens":{"access_token":"access-none","refresh_token":"refresh-none"},"last_refresh":"2026-04-23T00:00:00Z"}"#).unwrap();
        let saved_record = make_account(saved_home.clone(), "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");

        let result = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&saved_record))
            .unwrap();

        let preserved = result
            .materialized_account
            .expect("the displaced live account is preserved");
        assert_eq!(
            managed_home_key(&preserved.codex_home_path),
            managed_home_key(&saved_home)
        );
        assert_eq!(auth_bytes(&saved_home), live_before);
        let backup = result
            .replaced_managed_auth_backup
            .expect("the identity-less auth is backed up");
        assert_eq!(std::fs::read(&backup).unwrap(), br#"{"tokens":{"access_token":"access-none","refresh_token":"refresh-none"},"last_refresh":"2026-04-23T00:00:00Z"}"#);
        clear_promote_fixture();
    }

    #[test]
    fn repair_destination_ignores_legacy_rows_when_live_identity_is_unresolved() {
        let (_dir, root, _ambient) = promote_fixture();
        let legacy_home = root.join("managed-homes").join("legacy-empty");
        std::fs::create_dir_all(&legacy_home).unwrap();
        let legacy = CodexAccount::new(
            Uuid::new_v4(),
            None,
            None,
            None,
            None,
            legacy_home,
            CodexAccountSource::ManagedByApp,
            utc_now(),
            utc_now(),
            Some(utc_now()),
        );
        let live = CodexAccount::new(
            Uuid::new_v4(),
            None,
            None,
            None,
            None,
            root.join("ambient-codex"),
            CodexAccountSource::Ambient,
            utc_now(),
            utc_now(),
            Some(utc_now()),
        );

        let repaired = CodexAccountManager::new().repair_destination(&[&legacy], &live);

        assert!(matches!(repaired, Ok(None)));
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_does_not_back_up_when_importing_a_fresh_home() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");

        let result = CodexAccountManager::new()
            .promote_account(&target, &[])
            .unwrap();

        assert!(result.materialized_account.is_some());
        assert!(result.replaced_managed_auth_backup.is_none());
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_aborts_when_preserved_copy_changes_before_swap() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let reused = root.join("managed-homes").join("live-old");
        std::fs::create_dir_all(&reused).unwrap();
        write_auth(&reused, "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let hook_home = reused.clone();

        let error = CodexAccountManager::new()
            .promote_account_with_recheck_hook(&target, &[], || {
                write_auth_undated(&hook_home, "live@example.com", "acct-live");
            })
            .unwrap_err();

        assert!(error.to_string().contains("does not match the live auth.json"));
        assert_eq!(auth_bytes(&ambient), live_before);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_aborts_when_live_auth_changes_mid_transaction() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_bytes = auth_bytes(&target.codex_home_path);
        let hook_ambient = ambient.clone();

        let error = CodexAccountManager::new()
            .promote_account_with_recheck_hook(&target, &[], || {
                write_auth(&hook_ambient, "other@example.com", "acct-other");
            })
            .unwrap_err();

        assert!(
            error
                .to_string()
                .contains("The live Codex auth.json changed while it was being promoted")
        );
        assert_eq!(
            load_identity(&ambient).unwrap().provider_account_id.as_deref(),
            Some("acct-other")
        );
        assert_ne!(auth_bytes(&ambient), target_bytes);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_target_auth_without_email() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let home = root.join("managed-homes").join("acct-target");
        std::fs::create_dir_all(&home).unwrap();
        write_user_auth(&home, "", "acct-target", "auth0|acct-target");
        let target = make_account(home, "target@example.com", "acct-target");

        let error = CodexAccountManager::new()
            .promote_account(&target, &[])
            .unwrap_err();

        assert!(error.to_string().contains("has no email"));
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(managed_home_count(&root), 1);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_target_whose_selected_workspace_differs_from_auth_default() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let mut target = managed_target(&root, "target@example.com", "acct-target");
        target.workspace_account_id = Some("acct-target-other-workspace".to_string());

        let error = CodexAccountManager::new()
            .promote_account(&target, &[])
            .unwrap_err();

        assert!(error.to_string().contains("selected workspace differs"));
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(managed_home_count(&root), 1);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_refreshes_the_first_of_two_managed_homes_holding_the_live_identity() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let first = root.join("managed-homes").join("live-a");
        let second = root.join("managed-homes").join("live-b");
        for home in [&first, &second] {
            std::fs::create_dir_all(home).unwrap();
            write_auth_undated(home, "live@example.com", "acct-live");
        }
        let first_before = auth_bytes(&first);
        let second_before = auth_bytes(&second);
        assert_ne!(first_before, live_before);
        // Saved out of key order, so "first" must come from the home key.
        let saved = [
            make_account(second.clone(), "live@example.com", "acct-live"),
            make_account(first.clone(), "live@example.com", "acct-live"),
        ];
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_bytes = auth_bytes(&target.codex_home_path);

        let result = CodexAccountManager::new()
            .promote_account(&target, &saved)
            .unwrap();

        let preserved = result
            .materialized_account
            .expect("the displaced live account is preserved");
        assert_eq!(
            managed_home_key(&preserved.codex_home_path),
            managed_home_key(&first)
        );
        // The id comes from the row that owns the refreshed home.
        assert_eq!(preserved.id, saved[1].id);
        assert_eq!(auth_bytes(&first), live_before);
        assert_eq!(auth_bytes(&second), second_before);
        assert_eq!(auth_bytes(&ambient), target_bytes);
        let backup = result
            .replaced_managed_auth_backup
            .expect("the replaced managed auth is backed up");
        assert_eq!(std::fs::read(&backup).unwrap(), first_before);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_aborts_when_saved_home_for_live_identity_holds_another_account() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let saved_home = root.join("managed-homes").join("saved-live");
        std::fs::create_dir_all(&saved_home).unwrap();
        write_auth(&saved_home, "other@example.com", "acct-other");
        let saved_before = auth_bytes(&saved_home);
        let saved_record = make_account(saved_home.clone(), "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let target_before = auth_bytes(&target.codex_home_path);

        let error = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&saved_record))
            .unwrap_err();

        assert!(error.to_string().contains("now holds a different account"));
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&saved_home), saved_before);
        assert_eq!(auth_bytes(&target.codex_home_path), target_before);
        // Nothing was imported either: only the saved and target homes exist.
        assert_eq!(managed_home_count(&root), 2);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_repairs_a_saved_home_whose_auth_is_missing() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let saved_home = root.join("managed-homes").join("saved-live");
        std::fs::create_dir_all(&saved_home).unwrap();
        let saved_record = make_account(saved_home.clone(), "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");

        let result = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&saved_record))
            .unwrap();

        let preserved = result
            .materialized_account
            .expect("the displaced live account is preserved");
        assert_eq!(
            managed_home_key(&preserved.codex_home_path),
            managed_home_key(&saved_home)
        );
        assert_eq!(auth_bytes(&saved_home), live_before);
        assert!(result.replaced_managed_auth_backup.is_none());
        assert_eq!(managed_home_count(&root), 2);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_registers_a_displaced_account_missing_from_the_store() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let store = AccountStore::new();
        store.save(std::slice::from_ref(&target), None).unwrap();

        let result = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&target))
            .unwrap();

        let preserved = result
            .materialized_account
            .expect("the displaced live account is preserved");
        let saved = store.load_accounts().unwrap();
        assert_eq!(saved.len(), 2);
        let row = saved
            .iter()
            .find(|account| account.id == preserved.id)
            .expect("the displaced account is saved");
        assert_eq!(
            managed_home_key(&row.codex_home_path),
            managed_home_key(&preserved.codex_home_path)
        );
        assert_eq!(row.email_hint.as_deref(), Some("live@example.com"));
        assert!(row.source == CodexAccountSource::ManagedByApp);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_updates_the_saved_row_of_a_refreshed_home_in_place() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let home = root.join("managed-homes").join("saved-live");
        std::fs::create_dir_all(&home).unwrap();
        write_auth(&home, "live@example.com", "acct-live");
        let saved_live = make_account(home.clone(), "live@example.com", "acct-live");
        let target = managed_target(&root, "target@example.com", "acct-target");
        let store = AccountStore::new();
        store
            .save(&[saved_live.clone(), target.clone()], None)
            .unwrap();

        let result = CodexAccountManager::new()
            .promote_account(&target, &[saved_live.clone(), target.clone()])
            .unwrap();

        let preserved = result.materialized_account.unwrap();
        assert_eq!(preserved.id, saved_live.id);
        let saved = store.load_accounts().unwrap();
        assert_eq!(saved.len(), 2);
        assert!(saved.iter().any(|account| account.id == saved_live.id));
        assert!(saved.iter().any(|account| account.id == target.id));
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_a_target_home_signed_in_as_another_account() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let home = root.join("managed-homes").join("acct-target");
        std::fs::create_dir_all(&home).unwrap();
        // Same workspace, signed in by another user.
        write_user_auth(&home, "other@example.com", "acct-target", "auth0|other-user");
        let target_before = auth_bytes(&home);
        let target = make_account(home.clone(), "target@example.com", "acct-target");

        let error = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&target))
            .unwrap_err();

        assert!(error.to_string().contains("now holds a different account"));
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&home), target_before);
        assert_eq!(managed_home_count(&root), 1);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_a_stale_target_row_even_when_it_matches_live() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "target@example.com", "acct-target");
        let live_before = auth_bytes(&ambient);
        let home = root.join("managed-homes").join("acct-target");
        std::fs::create_dir_all(&home).unwrap();
        // Same workspace, signed in by another user since the row was saved.
        write_user_auth(&home, "other@example.com", "acct-target", "auth0|other-user");
        let target_before = auth_bytes(&home);
        let target = make_account(home.clone(), "target@example.com", "acct-target");

        let error = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&target))
            .unwrap_err();

        assert!(error.to_string().contains("now holds a different account"));
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(auth_bytes(&home), target_before);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_accepts_a_legacy_target_row_without_ids_by_email() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let mut target = managed_target(&root, "target@example.com", "acct-target");
        target.provider_account_id = None;
        target.workspace_account_id = None;
        let target_bytes = auth_bytes(&target.codex_home_path);

        let result = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&target))
            .unwrap();

        assert!(result.replaced_live_auth);
        assert_eq!(auth_bytes(&ambient), target_bytes);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_a_legacy_target_row_whose_subject_changed() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "live@example.com", "acct-live");
        let live_before = auth_bytes(&ambient);
        let mut target = managed_target(&root, "target@example.com", "acct-target");
        target.provider_account_id = None;
        target.workspace_account_id = None;
        target.auth_subject = Some("auth0|saved-user".to_string());
        // Same email, but signed in as another user since the row was saved.
        write_user_auth(
            &target.codex_home_path,
            "target@example.com",
            "acct-target",
            "auth0|other-user",
        );

        let error = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&target))
            .unwrap_err();

        assert!(error.to_string().contains("now holds a different account"));
        assert_eq!(auth_bytes(&ambient), live_before);
        clear_promote_fixture();
    }

    #[test]
    fn promote_account_rejects_importing_a_live_account_without_email() {
        let (_dir, root, ambient) = promote_fixture();
        write_user_auth(&ambient, "", "acct-live", "auth0|acct-live");
        let live_before = auth_bytes(&ambient);
        let target = managed_target(&root, "target@example.com", "acct-target");

        let error = CodexAccountManager::new()
            .promote_account(&target, std::slice::from_ref(&target))
            .unwrap_err();

        assert!(error.to_string().contains("has no email"));
        assert_eq!(auth_bytes(&ambient), live_before);
        assert_eq!(managed_home_count(&root), 1);
        clear_promote_fixture();
    }

    /// The promote identity comes from the snapshot it was given, not from a
    /// second read of the live file, which may have changed in between.
    #[test]
    fn ambient_account_from_contents_uses_the_snapshot_not_the_file_on_disk() {
        let (_dir, root, ambient) = promote_fixture();
        write_auth(&ambient, "disk@example.com", "acct-disk");
        let snapshot_home = root.join("snapshot");
        std::fs::create_dir_all(&snapshot_home).unwrap();
        write_auth(&snapshot_home, "snapshot@example.com", "acct-snapshot");
        let snapshot = std::fs::read_to_string(snapshot_home.join("auth.json")).unwrap();

        let account = ambient_account_from_contents(&snapshot, &ambient, &[])
            .expect("the snapshot is an account");

        assert_eq!(account.provider_account_id.as_deref(), Some("acct-snapshot"));
        assert_eq!(account.email_hint.as_deref(), Some("snapshot@example.com"));
        assert_eq!(account.codex_home_path, ambient);
        assert!(account.source == CodexAccountSource::Ambient);
        assert!(ambient_account_from_contents("not json", &ambient, &[]).is_none());
        clear_promote_fixture();
    }
}
