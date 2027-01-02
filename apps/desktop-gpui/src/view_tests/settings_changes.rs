//! GPUI view tests that change settings through `SettingsView::update`.
//! Each saving test holds `super::save_lock()`, because all view tests share one temp settings file.
//! Only settings whose change runs no save follow-up (refresh, float bar, stay awake, currency) are used.

use gpui::{TestAppContext, WindowHandle};

use codexbar::settings::Settings;

use crate::settings_window::{Nav, Pane, SettingsView};

/// Puts the shared temp settings back when the test ends, also after a failed assert.
struct RestoreSettings(Settings);

impl Drop for RestoreSettings {
    fn drop(&mut self) {
        let _ = self.0.save();
    }
}

fn set_enabled(ids: &[codexbar::core::ProviderId]) -> RestoreSettings {
    super::isolate_settings();
    let previous = Settings::load();
    Settings::update(|s| {
        s.enabled_providers = ids.iter().map(|id| id.cli_name().to_string()).collect();
    })
    .expect("settings save");
    RestoreSettings(previous)
}

fn open(cx: &mut TestAppContext, pane: Pane) -> WindowHandle<SettingsView> {
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(pane, window, cx));
    cx.run_until_parked();
    window
}

/// Applies `change` through the same `update` path the pane controls use, then
/// returns the view's settings and the settings read back from the file.
fn change_and_read_back(
    cx: &mut TestAppContext,
    window: WindowHandle<SettingsView>,
    change: impl FnOnce(&mut Settings),
) -> (Settings, Settings) {
    window
        .update(cx, |view, _, cx| view.update(cx, change))
        .expect("settings window should stay open");
    cx.run_until_parked();
    let viewed = window
        .update(cx, |view, _, _| view.settings.clone())
        .expect("settings window should stay open");
    (viewed, Settings::load())
}

fn nav_state(
    cx: &mut TestAppContext,
    window: WindowHandle<SettingsView>,
) -> (Nav, Vec<Nav>, Vec<Nav>) {
    window
        .update(cx, |view, _, _| {
            (view.nav.clone(), view.back.clone(), view.forward.clone())
        })
        .expect("settings window should stay open")
}

#[test]
fn settings_navigation_moves_back_and_forward() {
    let mut cx = super::test_cx();
    let window = open(&mut cx, Pane::General);
    let general = Nav {
        pane: Pane::General,
        provider: None,
    };
    let notifications = Nav {
        pane: Pane::Notifications,
        provider: None,
    };
    let menu = Nav {
        pane: Pane::Menu,
        provider: None,
    };

    window
        .update(&mut cx, |view, _, cx| {
            view.navigate(notifications.clone(), cx)
        })
        .expect("settings window should stay open");
    window
        .update(&mut cx, |view, _, cx| view.navigate(menu.clone(), cx))
        .expect("settings window should stay open");
    assert_eq!(
        nav_state(&mut cx, window),
        (
            menu.clone(),
            vec![general.clone(), notifications.clone()],
            vec![]
        )
    );

    window
        .update(&mut cx, |view, _, cx| view.go_back(cx))
        .expect("settings window should stay open");
    assert_eq!(
        nav_state(&mut cx, window),
        (
            notifications.clone(),
            vec![general.clone()],
            vec![menu.clone()]
        )
    );

    window
        .update(&mut cx, |view, _, cx| view.go_forward(cx))
        .expect("settings window should stay open");
    assert_eq!(
        nav_state(&mut cx, window),
        (menu, vec![general, notifications], vec![])
    );
}

#[test]
fn settings_general_start_minimized_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::General);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.start_minimized)
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| s.start_minimized = on);
    assert_eq!(viewed.start_minimized, on);
    assert_eq!(saved.start_minimized, on);
}

#[test]
fn settings_menu_bar_color_pace_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::MenuBar);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.menu_bar_color_pace)
        .expect("settings window should stay open");

    let (viewed, saved) =
        change_and_read_back(&mut cx, window, move |s| s.menu_bar_color_pace = on);
    assert_eq!(viewed.menu_bar_color_pace, on);
    assert_eq!(saved.menu_bar_color_pace, on);
}

#[test]
fn settings_menu_bar_color_by_provider_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::MenuBar);
    let on = !window
        .update(&mut cx, |view, _, _| {
            view.settings.menu_bar_color_by_provider
        })
        .expect("settings window should stay open");

    let (viewed, saved) =
        change_and_read_back(&mut cx, window, move |s| s.menu_bar_color_by_provider = on);
    assert_eq!(viewed.menu_bar_color_by_provider, on);
    assert_eq!(saved.menu_bar_color_by_provider, on);
}

#[test]
fn settings_menu_refresh_on_open_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Menu);
    let on = !window
        .update(&mut cx, |view, _, _| {
            view.settings.refresh_all_providers_on_menu_open
        })
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| {
        s.refresh_all_providers_on_menu_open = on
    });
    assert_eq!(viewed.refresh_all_providers_on_menu_open, on);
    assert_eq!(saved.refresh_all_providers_on_menu_open, on);
}

#[test]
fn settings_notifications_show_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Notifications);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.show_notifications)
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| s.show_notifications = on);
    assert_eq!(viewed.show_notifications, on);
    assert_eq!(saved.show_notifications, on);
}

#[test]
fn settings_notifications_sound_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Notifications);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.sound_enabled)
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| s.sound_enabled = on);
    assert_eq!(viewed.sound_enabled, on);
    assert_eq!(saved.sound_enabled, on);
}

#[test]
fn settings_advanced_hide_personal_info_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Advanced);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.hide_personal_info)
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| s.hide_personal_info = on);
    assert_eq!(viewed.hide_personal_info, on);
    assert_eq!(saved.hide_personal_info, on);
}

#[test]
fn settings_advanced_error_reporting_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Advanced);
    let off = window
        .update(&mut cx, |view, _, _| view.settings.error_reporting_enabled)
        .expect("settings window should stay open");
    assert!(!off, "error reporting is off by default");

    window
        .update(&mut cx, |view, _, cx| view.set_error_reporting(true, cx))
        .expect("settings window should stay open");
    cx.run_until_parked();
    assert!(Settings::load().error_reporting_enabled);

    let (viewed, saved) = change_and_read_back(&mut cx, window, |s| {
        s.hide_personal_info = !s.hide_personal_info
    });
    assert!(viewed.error_reporting_enabled);
    assert!(saved.error_reporting_enabled);

    window
        .update(&mut cx, |view, _, cx| view.set_error_reporting(false, cx))
        .expect("settings window should stay open");
    cx.run_until_parked();
    assert!(!Settings::load().error_reporting_enabled);
    assert!(Settings::load().error_reporting_prompted);
}

#[test]
fn credentials_changed_replaces_an_enabled_row_with_a_pending_row_and_starts_one_refresh() {
    use crate::model;
    use codexbar::core::ProviderId;
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let target = ProviderId::Codex;
    let other = ProviderId::Claude;
    let _restore = set_enabled(&[target, other]);
    let providers =
        model::load_providers_from(r#"[{"providerId":"codex"},{"providerId":"claude"}]"#);
    assert_eq!(providers.len(), 2);
    cx.update(|app| {
        crate::install_store(providers, None, None, app);
        let store = crate::store(app);
        store.update(app, |s, _| {
            let stamp = std::time::Instant::now();
            s.refreshed.insert(target, stamp);
            s.refreshed.insert(other, stamp);
        });
        crate::credentials_changed(app, target);
        let s = store.read(app);
        assert_eq!(
            s.refresh_starts,
            [codexbar::core::RefreshInteraction::Background]
        );
        assert!(s.refreshing);
        assert_eq!(
            s.providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec![target.cli_name(), other.cli_name()]
        );
        assert_eq!(
            s.providers[0].error.as_deref(),
            Some("Account changed. Refreshing Codex usage…")
        );
        assert!(s.providers[0].windows.is_empty());
        assert!(!s.refreshed.contains_key(&target));
        assert!(s.refreshed.contains_key(&other));
    });
}

#[test]
fn credentials_changed_clears_a_disabled_provider_without_a_row_or_refresh() {
    use crate::model;
    use codexbar::core::ProviderId;
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let target = ProviderId::Perplexity;
    let enabled = ProviderId::Codex;
    let _restore = set_enabled(&[enabled]);
    let providers =
        model::load_providers_from(r#"[{"providerId":"codex"},{"providerId":"perplexity"}]"#);
    assert_eq!(providers.len(), 2);
    cx.update(|app| {
        crate::install_store(providers, None, None, app);
        let store = crate::store(app);
        store.update(app, |s, _| {
            let stamp = std::time::Instant::now();
            s.refreshed.insert(target, stamp);
            s.refreshed.insert(enabled, stamp);
        });
        crate::credentials_changed(app, target);
        let s = store.read(app);
        assert!(s.refresh_starts.is_empty());
        assert!(!s.refreshing);
        assert_eq!(
            s.providers
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            vec![enabled.cli_name()]
        );
        assert!(!s.refreshed.contains_key(&target));
        assert!(s.refreshed.contains_key(&enabled));
    });
}

#[test]
fn credentials_changed_many_starts_one_refresh_for_several_ids() {
    use crate::model;
    use codexbar::core::ProviderId;
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let ids = [ProviderId::Codex, ProviderId::Claude];
    let _restore = set_enabled(&ids);
    let providers =
        model::load_providers_from(r#"[{"providerId":"codex"},{"providerId":"claude"}]"#);
    cx.update(|app| {
        crate::install_store(providers, None, None, app);
        let store = crate::store(app);
        crate::credentials_changed_many(app, &ids, codexbar::core::RefreshInteraction::Background);
        let s = store.read(app);
        assert_eq!(
            s.refresh_starts,
            [codexbar::core::RefreshInteraction::Background]
        );
        assert!(s.refreshing);
        assert_eq!(s.providers.len(), 2);
        assert!(s.providers.iter().all(|p| p.error.is_some()));
    });
}

#[test]
fn an_account_change_starts_a_user_refresh() {
    use codexbar::core::{ProviderId, RefreshInteraction};
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let _restore = set_enabled(&[ProviderId::Codex]);
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        crate::account_changed(app, ProviderId::Codex);
        assert_eq!(
            crate::store(app).read(app).refresh_starts,
            [RefreshInteraction::UserInitiated]
        );
    });
}

#[test]
fn a_provider_enabled_and_keyed_during_a_round_keeps_its_row_and_is_fetched_next() {
    use codexbar::core::{ProviderId, RefreshInteraction};
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let (running, added) = (ProviderId::Codex, ProviderId::Zai);
    let _restore = set_enabled(&[running]);
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        crate::refresh_all(app);
        let epochs = crate::live::credential_epochs();
        let _enabled = set_enabled(&[running, added]);
        crate::credentials_changed(app, added);
        let store = crate::store(app);
        assert_eq!(store.read(app).refresh_starts.len(), 1);
        crate::publish_round(Default::default(), &epochs, &[running], app);
        let s = store.read(app);
        assert_eq!(s.providers.len(), 1);
        assert_eq!(s.providers[0].id, added.cli_name());
        assert!(s.providers[0].error.is_some());
        assert_eq!(s.refresh_starts, [RefreshInteraction::UserInitiated; 2]);
        assert!(s.refreshing);
    });
}

#[test]
fn a_provider_turned_off_keyed_and_on_again_during_a_round_is_fetched_next() {
    use codexbar::core::{ProviderId, RefreshInteraction};
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let (other, keyed) = (ProviderId::Codex, ProviderId::Zai);
    let _restore = set_enabled(&[other, keyed]);
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        crate::refresh_all(app);
        let epochs = crate::live::credential_epochs();
        {
            let _off = set_enabled(&[other]);
            crate::credentials_changed(app, keyed);
        }
        // `keyed` is on again, and its own refresh found the round running.
        crate::refresh_all(app);
        let store = crate::store(app);
        assert_eq!(store.read(app).refresh_starts.len(), 1);
        crate::publish_round(Default::default(), &epochs, &[other, keyed], app);
        let s = store.read(app);
        assert_eq!(s.refresh_starts, [RefreshInteraction::UserInitiated; 2]);
        assert!(!s.refreshed.contains_key(&keyed));
    });
}

/// The account actions need real logins to run, so this reads their source.
#[test]
fn account_switches_start_a_user_refresh() {
    let codex = include_str!("../settings_window/providers_pane/codex_accounts.rs");
    let claude = include_str!("../settings_window/providers_pane/claude_accounts.rs");
    let grok = include_str!("../settings_window/providers_pane/grok_accounts.rs");
    let swap = include_str!("../settings_window/providers_pane/claude_swap_accounts.rs");
    for (name, source, call) in [
        (
            "codex sign-in actions",
            codex,
            "matches!(act, CodexAct::Switch(_) | CodexAct::Reauth(_))",
        ),
        (
            "codex",
            codex,
            "if invalidate && signed_in { crate::account_changed(cx, ProviderId::Codex); }",
        ),
        (
            "claude",
            claude,
            "else if invalidate { crate::account_changed(cx, ProviderId::Claude); }",
        ),
        (
            "grok",
            grok,
            "if invalidate { crate::account_changed(cx, ProviderId::Grok); }",
        ),
        (
            "claude-swap",
            swap,
            "if invalidate { crate::account_changed(cx, ProviderId::Claude);",
        ),
    ] {
        let source = source.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(source.contains(call), "{name}: expected `{call}`");
    }
}

#[test]
fn a_credential_change_during_a_round_starts_one_refresh_when_it_ends() {
    use codexbar::core::{ProviderId, RefreshInteraction};
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let id = ProviderId::Codex;
    let _restore = set_enabled(&[id]);
    // The refresh a user asked for wins over a background one, in either order.
    let user = RefreshInteraction::UserInitiated;
    let background = RefreshInteraction::Background;
    for (first, second, expected) in [
        (background, background, background),
        (user, background, user),
        (background, user, user),
    ] {
        cx.update(|app| {
            crate::install_store(Vec::new(), None, None, app);
            crate::refresh_all(app);
            let epochs = crate::live::credential_epochs();
            crate::credentials_changed_many(app, &[id], first);
            crate::credentials_changed_many(app, &[id], second);
            crate::publish_round(Default::default(), &epochs, &[id], app);
            assert_eq!(crate::store(app).read(app).refresh_starts, [user, expected]);
            // Nothing changed during the second round, so no third one starts.
            let epochs = crate::live::credential_epochs();
            crate::publish_round(Default::default(), &epochs, &[id], app);
            assert_eq!(crate::store(app).read(app).refresh_starts.len(), 2);
        });
    }
}

#[test]
fn enabling_a_provider_during_a_round_makes_the_follow_up_user_initiated() {
    use codexbar::core::{ProviderId, RefreshInteraction};
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let (other, turned_on) = (ProviderId::Codex, ProviderId::Zai);
    let _restore = set_enabled(&[other, turned_on]);
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        crate::refresh_all(app);
        let epochs = crate::live::credential_epochs();
        // Off, key changed, then on again while the round runs.
        {
            let _off = set_enabled(&[other]);
            crate::credentials_changed(app, turned_on);
        }
        let _on = set_enabled(&[other, turned_on]);
        crate::provider_enabled_during_round(app, turned_on);
        crate::refresh_all(app);
        // Another provider's background change is queued during the same round.
        crate::credentials_changed(app, other);
        let store = crate::store(app);
        assert_eq!(store.read(app).refresh_starts.len(), 1);
        crate::publish_round(Default::default(), &epochs, &[other, turned_on], app);
        let s = store.read(app);
        assert_eq!(
            s.refresh_starts,
            [
                RefreshInteraction::UserInitiated,
                RefreshInteraction::UserInitiated
            ]
        );
        assert!(s.enabled_during_round.is_empty());
    });
}

#[test]
fn turning_a_provider_on_from_the_tray_menu_during_a_round_fetches_it_again() {
    use codexbar::core::{ProviderId, RefreshInteraction};
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let id = ProviderId::Zai;
    let _restore = set_enabled(&[id]);
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        crate::refresh_all(app);
        let epochs = crate::live::credential_epochs();
        crate::tray::toggle_provider(id.cli_name(), app);
        assert!(crate::store(app).read(app).enabled_during_round.is_empty());
        crate::tray::toggle_provider(id.cli_name(), app);
        crate::publish_round(Default::default(), &epochs, &[id], app);
        let user = RefreshInteraction::UserInitiated;
        assert_eq!(crate::store(app).read(app).refresh_starts, [user, user]);
    });
}

#[test]
fn switching_a_provider_off_and_on_during_a_round_fetches_it_again() {
    use codexbar::core::{ProviderId, RefreshInteraction};
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let id = ProviderId::Zai;
    let _restore = set_enabled(&[id]);
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        crate::refresh_all(app);
        let epochs = crate::live::credential_epochs();
        drop(set_enabled(&[]));
        crate::provider_enabled_during_round(app, id);
        crate::refresh_all(app);
        // The round already covers the provider and no key changed.
        crate::publish_round(Default::default(), &epochs, &[id], app);
        let user = RefreshInteraction::UserInitiated;
        assert_eq!(crate::store(app).read(app).refresh_starts, [user, user]);
        crate::publish_round(Default::default(), &epochs, &[id], app);
        assert_eq!(crate::store(app).read(app).refresh_starts.len(), 2);
    });
}

#[test]
fn copilot_and_kiro_sign_ins_start_a_user_refresh() {
    for (source, name) in [
        (
            include_str!("../settings_window/providers_pane/token_accounts.rs"),
            "Copilot",
        ),
        (
            include_str!("../settings_window/providers_pane/quick_actions.rs"),
            "Kiro",
        ),
    ] {
        let source = source.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(source.contains(&format!("crate::account_changed(cx, ProviderId::{name});")));
        assert!(!source.contains(&format!(
            "crate::credentials_changed(cx, ProviderId::{name});"
        )));
    }
}

#[test]
fn renaming_a_claude_token_account_updates_its_row_without_a_refresh() {
    use crate::accounts::Sources;
    use codexbar::core::{ProviderAccountData, ProviderId, TokenAccount, TokenAccountStore};
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let file = TokenAccountStore::default_path();
    assert_eq!(
        file.parent(),
        Settings::settings_path()
            .as_deref()
            .and_then(|p| p.parent()),
        "the test must not touch the real token accounts"
    );
    let store = TokenAccountStore::new();
    let mut data = ProviderAccountData::new();
    data.add_account(TokenAccount::new("Old name", "test-token"));
    store
        .save_provider(ProviderId::Claude, &data)
        .expect("token accounts save");
    cx.update(|app| {
        let loaded = Sources {
            claude_tokens: crate::accounts::load_claude_tokens(
                &codexbar::settings::Settings::load(),
            ),
            ..Default::default()
        };
        crate::install_store(Vec::new(), None, Some(loaded.clone()), app);
        let labels = |app: &gpui::App| -> Vec<String> {
            let accounts = crate::store(app).read(app).accounts.as_ref();
            let rows = &accounts.expect("account sources stay on").claude_tokens;
            rows.iter().map(|a| a.label.clone()).collect()
        };
        assert_eq!(labels(app), ["Old name"]);

        data.accounts[0].label = "New name".into();
        store
            .save_provider(ProviderId::Claude, &data)
            .expect("token accounts save");
        crate::token_accounts_edited(app, ProviderId::Claude);
        assert_eq!(labels(app), ["New name"]);
        assert!(crate::store(app).read(app).refresh_starts.is_empty());

        // A round that loaded its rows before the edit can't bring the old name back.
        crate::store_account_sources(crate::store(app), 0, 0, Some(loaded), app);
        assert_eq!(labels(app), ["New name"]);
    });
    std::fs::remove_file(file).expect("temp token accounts removed");
}

/// Saves one Claude token account named `label` in the temp token-account file.
fn save_claude_token_account(label: &str) -> std::path::PathBuf {
    use codexbar::core::{ProviderAccountData, ProviderId, TokenAccount, TokenAccountStore};
    let file = TokenAccountStore::default_path();
    assert_eq!(
        file.parent(),
        Settings::settings_path()
            .as_deref()
            .and_then(|p| p.parent()),
        "the test must not touch the real token accounts"
    );
    let mut data = ProviderAccountData::new();
    data.add_account(TokenAccount::new(label, "test-token"));
    TokenAccountStore::new()
        .save_provider(ProviderId::Claude, &data)
        .expect("token accounts save");
    file
}

fn loaded_claude_accounts() -> crate::accounts::Sources {
    crate::accounts::Sources {
        claude_tokens: crate::accounts::load_claude_tokens(&codexbar::settings::Settings::load()),
        ..Default::default()
    }
}

fn claude_account_labels(app: &gpui::App) -> Vec<String> {
    let accounts = crate::store(app).read(app).accounts.as_ref();
    let rows = &accounts.expect("account sources are stored").claude_tokens;
    rows.iter().map(|a| a.label.clone()).collect()
}

#[test]
fn a_rename_before_the_first_account_load_is_not_lost() {
    use codexbar::core::ProviderId;
    let _guard = super::save_lock();
    let cx = super::test_cx();
    save_claude_token_account("Old name");
    cx.update(|app| {
        let loaded = loaded_claude_accounts();
        crate::install_store(Vec::new(), None, None, app);
        save_claude_token_account("New name");
        crate::token_accounts_edited(app, ProviderId::Claude);
        crate::store_account_sources(crate::store(app), 0, 0, Some(loaded), app);
        assert_eq!(claude_account_labels(app), ["New name"]);
    });
    std::fs::remove_file(codexbar::core::TokenAccountStore::default_path())
        .expect("temp token accounts removed");
}

#[test]
fn a_rename_while_claude_waits_for_a_refresh_keeps_its_rows_cleared() {
    use codexbar::core::ProviderId;
    let _guard = super::save_lock();
    let cx = super::test_cx();
    let _settings = set_enabled(&[ProviderId::Claude]);
    save_claude_token_account("Old name");
    cx.update(|app| {
        let loaded = loaded_claude_accounts();
        let row = crate::live::pending_provider(ProviderId::Claude);
        crate::install_store(vec![row], None, Some(loaded.clone()), app);
        // A running round keeps the test from starting a real fetch.
        crate::store(app).update(app, |s, _| s.refreshing = true);
        crate::credentials_changed(app, ProviderId::Claude);
        let edits = crate::store(app).read(app).token_account_edits;
        save_claude_token_account("New name");
        crate::token_accounts_edited(app, ProviderId::Claude);
        assert!(claude_account_labels(app).is_empty());

        let round = crate::store(app).read(app).round;
        crate::store_account_sources(crate::store(app), round, edits, Some(loaded), app);
        assert_eq!(claude_account_labels(app), ["New name"]);
    });
    std::fs::remove_file(codexbar::core::TokenAccountStore::default_path())
        .expect("temp token accounts removed");
}

/// Saves Cursor cookie accounts with the first one active; returns their ids.
fn save_cursor_accounts(labels: &[&str]) -> Vec<codexbar::core::TokenAccountId> {
    use codexbar::core::{ProviderAccountData, ProviderId, TokenAccount, TokenAccountStore};
    let mut data = ProviderAccountData::new();
    for label in labels {
        data.add_account(TokenAccount::new(*label, "WorkosCursorSessionToken=test"));
    }
    TokenAccountStore::new()
        .save_provider(ProviderId::Cursor, &data)
        .expect("token accounts save");
    data.accounts.iter().map(|account| account.id).collect()
}

#[test]
fn an_account_can_be_activated_again_after_a_failed_save() {
    use codexbar::core::{ProviderId, TokenAccountStore};
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let _settings = set_enabled(&[]);
    let id = ProviderId::Cursor;
    let account = save_cursor_accounts(&["Work"])[0];
    Settings::update(|s| s.set_cookie_source(id, "auto")).expect("settings save");
    let window = open(&mut cx, Pane::General);
    window
        .update(&mut cx, |view, _, cx| {
            view.update_with(
                cx,
                |_| Err(std::io::Error::other("disk full").into()),
                |s| s.set_cookie_source(id, "manual"),
            );
            assert_eq!(Settings::load().cookie_source(id), "auto");
            view.tok_activate(id, account, cx);
            assert_eq!(Settings::load().cookie_source(id), "manual");
        })
        .expect("settings window");
    std::fs::remove_file(TokenAccountStore::default_path()).expect("temp token accounts removed");
}

#[test]
fn set_active_follows_what_the_cli_saved_while_the_window_was_open() {
    use codexbar::core::{ProviderId, TokenAccountStore};
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let _settings = set_enabled(&[]);
    let id = ProviderId::Cursor;
    let store = TokenAccountStore::new();
    let accounts = save_cursor_accounts(&["Work", "Home"]);
    let active = || {
        let data = store.load_provider(id).expect("token accounts load");
        data.active_account().map(|account| account.id)
    };
    Settings::update(|s| s.set_cookie_source(id, "auto")).expect("settings save");
    let window = open(&mut cx, Pane::General);
    window
        .update(&mut cx, |view, _, cx| {
            // The CLI switches to Manual and moves "Home" to the front.
            Settings::update(|s| s.set_cookie_source(id, "manual")).expect("settings save");
            let mut data = store.load_provider(id).expect("token accounts load");
            data.move_account(accounts[1], 0).expect("move");
            store.save_provider(id, &data).expect("token accounts save");
            assert_eq!(view.settings.cookie_source(id), "auto");

            view.tok_set_active(id, accounts[1], cx);
            assert_eq!(active(), Some(accounts[1]));
            assert_eq!(view.settings.cookie_source(id), "manual");

            // An account that is no longer selected must not change the source.
            Settings::update(|s| s.set_cookie_source(id, "auto")).expect("settings save");
            view.tok_activate(id, accounts[0], cx);
            assert_eq!(Settings::load().cookie_source(id), "auto");
            let told = crate::settings_window::SettingsView::tok_error();
            assert!(told.is_some_and(|error| !error.is_empty()));

            // A removed account is reported and nothing else is selected.
            data.set_active_by_id(accounts[1]);
            data.remove_account(accounts[0]);
            store.save_provider(id, &data).expect("token accounts save");
            view.tok_set_active(id, accounts[0], cx);
            assert_eq!(active(), Some(accounts[1]));
            assert_eq!(Settings::load().cookie_source(id), "auto");
        })
        .expect("settings window");
    std::fs::remove_file(TokenAccountStore::default_path()).expect("temp token accounts removed");
}

#[test]
fn changing_a_fetch_setting_invalidates_only_that_provider() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::General);
    let changed = codexbar::core::ProviderId::Zai;
    let other = codexbar::core::ProviderId::OpenRouter;
    let before = crate::live::credential_epochs();
    change_and_read_back(&mut cx, window, |s| {
        s.set_api_region(changed, "zz-test-region");
    });
    let after = crate::live::credential_epochs();
    assert_eq!(
        after.get(&changed).copied().unwrap_or(0),
        before.get(&changed).copied().unwrap_or(0).wrapping_add(1)
    );
    assert_eq!(
        after.get(&other).copied().unwrap_or(0),
        before.get(&other).copied().unwrap_or(0)
    );
}

#[test]
fn changing_an_unrelated_setting_invalidates_no_provider() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::General);
    let providers = [
        codexbar::core::ProviderId::Vercel,
        codexbar::core::ProviderId::Synthetic,
    ];
    let before = crate::live::credential_epochs();
    change_and_read_back(&mut cx, window, |s| {
        s.start_minimized = !s.start_minimized;
    });
    let after = crate::live::credential_epochs();
    for id in providers {
        assert_eq!(
            after.get(&id).copied().unwrap_or(0),
            before.get(&id).copied().unwrap_or(0)
        );
    }
}

#[test]
fn settings_providers_sort_alphabetically_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Providers);
    let on = !window
        .update(&mut cx, |view, _, _| {
            view.settings.providers_sorted_alphabetically
        })
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| {
        s.providers_sorted_alphabetically = on
    });
    assert_eq!(viewed.providers_sorted_alphabetically, on);
    assert_eq!(saved.providers_sorted_alphabetically, on);
}

#[test]
fn settings_providers_order_change_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Providers);
    let mut order = window
        .update(&mut cx, |view, _, _| view.settings.provider_order.clone())
        .expect("settings window should stay open");
    order.reverse();

    let reversed = order.clone();
    let (viewed, _saved) =
        change_and_read_back(&mut cx, window, move |s| s.provider_order = reversed);
    assert_eq!(viewed.provider_order, order);
}

#[test]
fn a_late_older_round_does_not_replace_the_newer_account_list() {
    use crate::accounts;
    let cx = super::test_cx();
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        let store = crate::store(app);
        let newer = accounts::from_seed(
            r#"{"codex":[{"id":"new","label":"new@example.com","ordinal":1}]}"#,
        )
        .expect("newer sources");
        let older = accounts::from_seed(
            r#"{"codex":[{"id":"old","label":"old@example.com","ordinal":1}]}"#,
        )
        .expect("older sources");
        store.update(app, |s, _| s.round = 2);
        crate::store_account_sources(store.clone(), 2, 0, Some(newer.clone()), app);
        crate::store_account_sources(store.clone(), 1, 0, Some(older), app);
        assert_eq!(store.read(app).accounts, Some(newer));
    });
}

#[test]
fn a_credential_change_clears_that_providers_account_cards() {
    use crate::accounts::{self, Words};
    use crate::model;
    use codexbar::core::ProviderId;
    let _guard = super::save_lock();
    let _restore = set_enabled(&[ProviderId::Codex, ProviderId::Claude]);
    let providers =
        model::load_providers_from(r#"[{"providerId":"codex"},{"providerId":"claude"}]"#);
    let seed = accounts::from_seed(
        r#"{
            "codex":[
                {"id":"c1","label":"one@example.com","ordinal":1},
                {"id":"c2","label":"two@example.com","ordinal":2}
            ],
            "claudeTokens":[
                {"id":"t1","label":"a@example.com","ordinal":1},
                {"id":"t2","label":"b@example.com","ordinal":2}
            ]
        }"#,
    )
    .expect("synthetic account sources");
    let words = Words {
        account: "Account".into(),
        unavailable: "No usage data".into(),
        primary: "Primary".into(),
        secondary: "Secondary".into(),
        current: "Current login".into(),
    };
    for (id, name) in [(ProviderId::Codex, "codex"), (ProviderId::Claude, "claude")] {
        let cx = super::test_cx();
        cx.update(|app| {
            crate::install_store(providers.clone(), None, Some(seed.clone()), app);
            crate::credentials_changed(app, id);
            let s = crate::store(app).read(app);
            let sources = s.accounts.as_ref().expect("account sources stay on");
            let rows = accounts::expand(&s.providers, sources, false, &words);
            let matching: Vec<_> = rows.iter().filter(|e| e.provider.id == name).collect();
            assert_eq!(matching.len(), 1, "{name} should show one pending card");
            assert!(!matching[0].account);
            assert!(matching[0].provider.error.is_some());
        });
    }
}

/// The completion of a background credential write must not go through the Settings
/// view: `this.update` does nothing once the view is gone.
#[test]
fn background_credential_writes_report_on_the_app() {
    let sources = [
        (
            "api_key",
            include_str!("../settings_window/providers_pane/api_key.rs"),
        ),
        (
            "cookie",
            include_str!("../settings_window/providers_pane/cookie.rs"),
        ),
        (
            "credential_storage",
            include_str!("../settings_window/providers_pane/credential_storage.rs"),
        ),
        (
            "token_accounts",
            include_str!("../settings_window/providers_pane/token_accounts.rs"),
        ),
        (
            "quick_actions",
            include_str!("../settings_window/providers_pane/quick_actions.rs"),
        ),
        (
            "codex_accounts",
            include_str!("../settings_window/providers_pane/codex_accounts.rs"),
        ),
        (
            "claude_accounts",
            include_str!("../settings_window/providers_pane/claude_accounts.rs"),
        ),
        (
            "claude_swap_accounts",
            include_str!("../settings_window/providers_pane/claude_swap_accounts.rs"),
        ),
        (
            "grok_accounts",
            include_str!("../settings_window/providers_pane/grok_accounts.rs"),
        ),
    ];
    let reports = ["crate::credentials_changed(", "crate::account_changed("];
    for (name, source) in sources {
        let source = source.replace("\r\n", "\n");
        let on_app = source.split("cx.update(|cx|").skip(1).any(|rest| {
            let block = rest.split("this.update(").next().unwrap_or(rest);
            reports.iter().any(|call| block.contains(call))
        });
        assert!(on_app, "{name} reports the change on the app");
        for rest in source.split("this.update(cx,").skip(1) {
            // The view's block ends at `.ok();`, or before the next block on the app.
            let end = [".ok();", "cx.update(|cx|"]
                .iter()
                .filter_map(|mark| rest.find(mark))
                .min()
                .unwrap_or(rest.len());
            assert!(
                !reports.iter().any(|call| rest[..end].contains(call)),
                "{name} reports the change through the view"
            );
        }
    }
}

#[test]
fn account_changes_are_reported_before_usage_loads() {
    for (name, source, run, load) in [
        (
            "claude",
            include_str!("../settings_window/providers_pane/claude_accounts.rs"),
            "fn claude_run(",
            "load_claude_rows_with_usage()",
        ),
        (
            "grok",
            include_str!("../settings_window/providers_pane/grok_accounts.rs"),
            "fn grok_run(",
            "fetch_grok_usage(rows)",
        ),
        (
            "claude swap",
            include_str!("../settings_window/providers_pane/claude_swap_accounts.rs"),
            "fn swap_run(",
            "load_swap_accounts(",
        ),
    ] {
        let body = &source[source.find(run).expect("run function")..];
        let report = body.find("crate::account_changed(").expect("report");
        assert!(report < body.find(load).expect("load"), "{name}");
    }
}
