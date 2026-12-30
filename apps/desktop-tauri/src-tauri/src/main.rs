#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::time::Duration;

mod auto_refresh;
mod auto_resume;
mod coding_activity;
mod commands;
mod cookie_signin;
mod events;
mod floatbar;
mod geometry_store;
mod http_server;
mod powertoys;
mod proof_harness;
mod proof_tray_menu;
mod shell;
mod shortcut_bridge;
mod state;
mod status_poller;
mod stay_awake;
mod surface;
mod surface_target;
mod tray_accounts;
mod tray_bridge;
mod tray_menu;
mod tray_presentation;
mod tray_visibility;
mod usage_metric;
mod window_positioner;

use std::sync::Mutex;

use state::AppState;
use surface::SurfaceMode;
use tauri::Manager;

/// The one list of IPC commands the shell registers. `main` hands it to
/// `tauri::generate_handler`; the `export_bindings` test hands it to
/// `command_paths` and writes the names to the frontend's generated
/// `bridgeNames.ts`. Entries carry no `#[cfg]`, so debug, release and test
/// builds register the same names.
macro_rules! bridge_commands {
    ($($callback:tt)+) => {
        $($callback)+![
        commands::get_bootstrap_state,
        commands::get_provider_catalog,
        status_poller::get_provider_statuses,
        commands::get_settings_snapshot,
        commands::get_currency_rates,
        stay_awake::get_stay_awake_status,
        http_server::get_http_server_state,
        http_server::apply_http_server_config,
        commands::list_agent_sessions,
        commands::focus_agent_session,
        commands::update_settings,
        commands::get_hooks_config,
        commands::save_hooks_config,
        commands::set_surface_mode,
        commands::dismiss_tray_panel,
        commands::reset_flyout_position,
        commands::begin_flyout_gesture,
        commands::end_flyout_gesture,
        commands::reveal_tray_panel_window,
        commands::set_tray_panel_theme,
        commands::open_settings_window,
        commands::open_flyout_window,
        commands::close_settings_window,
        commands::get_current_surface_state,
        commands::refresh_providers,
        commands::refresh_providers_if_stale,
        commands::get_cached_providers,
        commands::get_provider_account_usage,
        commands::get_claude_swap_overview_accounts,
        commands::get_deepseek_pricing_status,
        commands::codex_accounts_list,
        commands::get_claude_accounts_state,
        commands::claude_reconciliation_state,
        commands::claude_account_add,
        commands::claude_account_cancel_login,
        commands::claude_account_save_current,
        commands::claude_account_remove,
        commands::claude_account_switch,
        commands::grok_accounts_list,
        commands::grok_account_add,
        commands::grok_account_reauthenticate,
        commands::grok_account_cancel_login,
        commands::grok_account_save_current,
        commands::grok_account_remove,
        commands::grok_account_switch,
        commands::grok_account_fetch,
        commands::claude_swap_accounts_list,
        commands::claude_swap_account_switch,
        commands::claude_swap_account_reauthenticate,
        commands::codex_account_add,
        commands::codex_account_reauthenticate,
        commands::codex_account_remove,
        commands::codex_account_switch,
        commands::codex_account_fetch,
        commands::codex_account_snapshots,
        commands::codex_account_restart_desktop,
        commands::get_codex_accounts_state,
        commands::get_credential_storage_status,
        commands::get_update_state,
        commands::check_for_updates,
        commands::download_update,
        commands::apply_update,
        commands::dismiss_update,
        commands::open_release_page,
        commands::get_api_keys,
        commands::get_api_key_providers,
        commands::set_api_key,
        commands::remove_api_key,
        commands::get_manual_cookies,
        commands::set_manual_cookie,
        commands::remove_manual_cookie,
        commands::list_detected_browsers,
        commands::import_browser_cookies,
        commands::start_cookie_sign_in,
        commands::cancel_cookie_sign_in,
        commands::get_cookie_sign_in_state,
        commands::get_token_account_providers,
        commands::get_token_accounts,
        commands::add_token_account,
        commands::update_token_account,
        commands::move_token_account,
        commands::remove_token_account,
        commands::set_active_token_account,
        commands::set_token_account_claude_config_dir,
        commands::get_app_info,
        commands::get_error_reporting_config,
        commands::get_safe_diagnostics,
        commands::get_provider_chart_data,
        commands::get_provider_local_usage_summary,
        commands::get_usage_spend_summary,
        commands::write_usage_spend_export,
        commands::export_preferences,
        commands::import_preferences,
        commands::get_spend_contract,
        commands::get_codex_workspaces_snapshot,
        commands::get_codex_session_tool_activity,
        commands::get_codex_session_details,
        commands::reorder_providers,
        commands::reorder_visible_providers,
        commands::restore_default_provider_order,
        commands::set_provider_cookie_source,
        commands::set_provider_browser,
        commands::set_provider_usage_source,
        commands::set_provider_auto_resume_after_quota_reset,
        commands::set_provider_optional_details,
        commands::get_openai_live_usage,
        commands::get_openai_org_rate_limits,
        commands::has_openrouter_management_api_key,
        commands::set_openrouter_management_api_key,
        commands::remove_openrouter_management_api_key,
        commands::has_vercel_access_token,
        commands::set_vercel_access_token,
        commands::remove_vercel_access_token,
        commands::get_provider_azure_api_version,
        commands::set_provider_azure_api_version,
        commands::get_provider_cookie_source_options,
        commands::get_provider_browser_choice,
        commands::set_provider_region,
        commands::get_provider_region_options,
        commands::set_provider_workspace_id,
        commands::set_provider_gateway_url,
        commands::get_provider_gateway_url,
        commands::get_provider_workspace_id,
        commands::get_gemini_cli_signed_in,
        commands::get_vertexai_status,
        commands::list_jetbrains_detected_ides,
        commands::set_jetbrains_ide_path,
        commands::get_kiro_status,
        commands::register_global_shortcut,
        commands::unregister_global_shortcut,
        commands::get_work_area_rect,
        commands::get_system_accent_color,
        commands::get_system_theme,
        commands::play_notification_sound,
        commands::open_external_url,
        commands::reanchor_tray_panel,
        commands::quit_app,
        commands::open_provider_dashboard,
        commands::open_provider_status_page,
        commands::get_provider_detail,
        commands::trigger_provider_login,
        commands::revoke_provider_credentials,
        commands::get_available_languages,
        commands::get_locale_strings,
        commands::set_ui_language,
        commands::open_path,
        tray_visibility::tray_visibility_status,
        tray_bridge::proof_activate_tray_item,
        floatbar::resize_float_bar,
        ]
    };
}

/// Each `bridge_commands!` path as written, e.g. `"commands::get_bootstrap_state"`.
#[cfg(test)]
macro_rules! command_paths {
    ($($path:path),* $(,)?) => {
        &[$(stringify!($path)),*]
    };
}

#[cfg(test)]
mod bridge_names;

const PROOF_ACTIVATION_DELAY: Duration = Duration::from_millis(0);
const VISIBLE_START_ACTIVATION_DELAY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LaunchBehavior {
    open_primary_window_at_start: bool,
    suppress_blur_dismiss: bool,
}

fn should_hide_close_request(mode: SurfaceMode) -> bool {
    matches!(
        mode,
        SurfaceMode::TrayPanel | SurfaceMode::PopOut | SurfaceMode::Settings
    )
}

/// Open the primary window: the tray-panel flyout, the only dashboard
/// layout. The legacy PopOut layout on `main` is retired, so launches and
/// relaunches use that same panel near the cursor, while tray clicks anchor it to the tray.
///
/// Spawned because building the flyout window synchronously can deadlock on
/// Windows (see `shell::flyout_window::open_or_focus`).
///
/// Launch and relaunch are not clicks in CodexBar, so the panel only asks
/// Windows for the foreground (`Activation::IfAllowed`): a launch from Start
/// or Explorer gets focus, a login-time or background launch does not.
fn open_primary_window(app: &tauri::AppHandle, delay: Duration) {
    // Capture the launch location before startup work or a delayed reveal moves the cursor.
    let cursor = app.cursor_position().ok().map(|point| (point.x, point.y));
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        if let Err(error) = shell::flyout_window::open_near_cursor(
            &app,
            cursor,
            shell::activation::Activation::IfAllowed,
        ) {
            tracing::warn!(%error, "failed to open the tray panel window");
        }
    });
}

fn should_open_primary_window_from_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|arg| {
        let normalized = arg
            .as_ref()
            .trim()
            .trim_start_matches(['-', '/'])
            .replace(['-', '_'], "")
            .to_ascii_lowercase();
        matches!(normalized.as_str(), "menubar" | "traypanel" | "tray")
    })
}

fn nonblank_launch_args<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .map(|arg| arg.as_ref().trim().to_string())
        .filter(|arg| !arg.is_empty())
        .collect()
}

fn should_reopen_primary_window_from_instance_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args = nonblank_launch_args(args);
    args.is_empty() || should_open_primary_window_from_args(&args)
}

fn launch_behavior<I, S>(force_visible: bool, start_minimized: bool, args: I) -> LaunchBehavior
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args = nonblank_launch_args(args);
    let explicit_primary_launch = should_open_primary_window_from_args(&args);
    let plain_desktop_launch = args.is_empty();

    LaunchBehavior {
        open_primary_window_at_start: force_visible
            || explicit_primary_launch
            || (plain_desktop_launch && !start_minimized),
        suppress_blur_dismiss: force_visible,
    }
}

fn should_suppress_blur_dismiss(launch: LaunchBehavior, proof_mode: bool) -> bool {
    launch.suppress_blur_dismiss || proof_mode
}

fn main() {
    // Per-process log file names: the shell writes codexbar-desktop.log so
    // its cached handle never blocks the CLI's rotation on Windows.
    // SAFETY: runs before any thread spawns; no concurrent env access exists.
    unsafe { std::env::set_var("CODEXBAR_PROCESS", "desktop") };
    codexbar::cost_scanner::enable_claude_transcript_store();
    codexbar::logging::install_panic_hook();
    codexbar::logging::init_with_error_reporting(false, false)
        .expect("failed to initialize logging");

    let proof_config = proof_harness::ProofConfig::from_env();
    let is_proof_mode = proof_config.is_some();
    proof_harness::install_window_origin_from_env(is_proof_mode);
    proof_harness::install_system_theme_from_env(is_proof_mode);
    proof_harness::install_config_path_from_env();
    let force_start_visible = std::env::var_os("CODEXBAR_START_VISIBLE").is_some();
    let mut settings = codexbar::settings::Settings::load();
    settings.apply_display_mode_fold_migration();
    settings.apply_quota_warning_migration();
    // Opt-in and read once here: the guard must outlive the event loop, and a
    // settings change takes effect on the next launch.
    let _error_reporting_guard =
        codexbar::error_reporting::init(&codexbar::error_reporting::ErrorReportingConfig {
            enabled: settings.error_reporting_enabled,
            dsn: option_env!("CODEXBAR_SENTRY_DSN"),
            release: codexbar::error_reporting::release_name(env!("CARGO_PKG_VERSION")),
        });
    let launch = launch_behavior(
        force_start_visible,
        settings.start_minimized,
        std::env::args().skip(1),
    );

    let mut initial_state = AppState::new();
    initial_state.proof_config = proof_config;
    initial_state.claude_account_usage = commands::load_account_usage_cache();
    initial_state.provider_account_usage = commands::load_provider_account_usage();
    initial_state.claude_swap_usage.cache = commands::load_claude_swap_usage();
    // Validate the complete proof seed before installing any snapshots, so an
    // invalid multi-provider fixture cannot leave a partial cache behind.
    if let Some(snapshots) = proof_harness::seed_usage_snapshots_from_env(
        initial_state.proof_config.as_ref(),
        settings.weekly_progress_work_days,
    ) {
        let seeded_at = std::time::Instant::now();
        for snapshot in &snapshots {
            tracing::info!(
                "proof-harness: seeded provider snapshot for '{}'",
                snapshot.provider_id
            );
            if let Some(provider) = codexbar::core::ProviderId::from_cli_name(&snapshot.provider_id)
            {
                initial_state
                    .provider_cache_updated_at_by_provider
                    .insert(provider, seeded_at);
                initial_state.seeded_provider_ids.insert(provider);
            }
        }
        initial_state.provider_cache.extend(snapshots);
        initial_state.provider_cache_updated_at = Some(seeded_at);
    }

    // Proof runs must never write the real http_server.json or bind a port:
    // the pathless controller makes apply fail with SaveFailed up front.
    let http_server_controller = if is_proof_mode {
        http_server::proof_controller()
    } else {
        http_server::controller()
    };
    let http_server_controller_for_exit = http_server_controller.clone();
    let has_usage_seed = !initial_state.seeded_provider_ids.is_empty();

    let context = tauri::generate_context!();
    if is_proof_mode {
        // Proof runs show surfaces for automation but never take focus.
        shell::activation::suppress_all();
    } else {
        // If CodexBar is already running, the single-instance plugin hands
        // this launch off to it; pass our foreground permission along first.
        shell::activation::grant_foreground_to_running_instance(&context.config().identifier);
    }

    tauri::Builder::default()
        .manage(Mutex::new(initial_state))
        .manage(commands::CurrencyRateCache::default())
        .manage(http_server_controller.clone())
        .plugin(shortcut_bridge::plugin())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if should_reopen_primary_window_from_instance_args(args.iter().skip(1)) {
                open_primary_window(app, Duration::ZERO);
            }
        }))
        .invoke_handler(shell::ipc_gate::guarded(bridge_commands!(
            tauri::generate_handler
        )))
        .setup(move |app| {
            if let Err(error) = codexbar::providers::claude::accounts::cleanup_abandoned_logins() {
                tracing::warn!("failed to clean abandoned Claude sign-in directories: {error}");
            }
            cookie_signin::remove_abandoned_profiles();
            if let Some(window) = app.get_webview_window("main") {
                shell::dwm::force_dark_caption(&window);
                window.hide()?;
            }
            tray_bridge::setup(app)?;
            if has_usage_seed {
                // A pinned seed makes the startup refresh skip as cache-fresh,
                // and only a published refresh repaints the tray.
                tray_bridge::refresh_tray_presentation(app.handle());
            }
            shortcut_bridge::register(app.handle());
            floatbar::install(app.handle());
            auto_refresh::install(app.handle().clone());
            stay_awake::install(app.handle().clone());
            if settings.powertoys_status_pipe_enabled {
                powertoys::install(app.handle().clone());
            }
            // Proof runs drive surfaces with synthetic data; they never bind the
            // user's saved server port.
            if !is_proof_mode {
                http_server::install(http_server_controller.clone());
            }

            // Give the WebView/event loop one turn to finish startup before
            // routing shortcut launches into the tray panel. Without this, the
            // Windows shell can leave only Tauri's tiny internal window visible.
            if is_proof_mode {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(PROOF_ACTIVATION_DELAY).await;
                    proof_harness::activate(&app_handle);
                });
            } else if launch.open_primary_window_at_start {
                if launch.suppress_blur_dismiss {
                    shell::flyout_window::keep_open_on_blur();
                }
                open_primary_window(app.handle(), VISIBLE_START_ACTIVATION_DELAY);
            }

            Ok(())
        })
        .on_window_event(move |window, event| {
            if floatbar::handle_window_event(window, event) {
                return;
            }
            if shell::flyout_window::handle_window_event(window, event) {
                return;
            }
            // Only the main window participates in blur-dismiss and close-to-hide.
            // The detached settings window uses normal OS close behavior.
            if window.label() != "main" {
                return;
            }
            match event {
                tauri::WindowEvent::Focused(false) => {
                    // Suppress blur-dismiss in proof mode so the window stays
                    // visible for automated screenshot capture.
                    if should_suppress_blur_dismiss(
                        launch,
                        proof_harness::is_proof_mode(window.app_handle()),
                    ) {
                        return;
                    }
                    // Grace period: ignore blur within 500ms of showing the panel.
                    // On Windows, the tray click can cause a spurious blur before
                    // the window fully acquires focus.
                    if let Some(st) = window.app_handle().try_state::<Mutex<AppState>>()
                        && st.lock().unwrap().was_tray_panel_recently_shown(
                            std::time::Instant::now(),
                            Duration::from_millis(500),
                        )
                    {
                        return;
                    }
                    if let Some(st) = window.app_handle().try_state::<Mutex<AppState>>()
                        && st
                            .lock()
                            .unwrap()
                            .is_gesture_blur_guard_active(std::time::Instant::now())
                    {
                        return;
                    }
                    // Blur in TrayPanel mode → auto-hide. Record successful
                    // dismissals so the same tray click cannot reopen it.
                    if matches!(
                        shell::hide_to_tray_if_current(window.app_handle(), |mode| {
                            mode == SurfaceMode::TrayPanel
                        }),
                        Ok(Some(_))
                    ) && let Some(st) = window.app_handle().try_state::<Mutex<AppState>>()
                    {
                        st.lock()
                            .unwrap()
                            .mark_blur_dismissed(std::time::Instant::now());
                    }
                }
                tauri::WindowEvent::Focused(true) => {
                    // A genuine refocus (after the gesture's own focus flicker
                    // has settled) re-arms the gesture guard so a later
                    // outside-click blur dismisses immediately again.
                    if let Some(st) = window.app_handle().try_state::<Mutex<AppState>>() {
                        st.lock()
                            .unwrap()
                            .clear_gesture_guard_on_refocus(std::time::Instant::now());
                    }
                }
                tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_) => {
                    // Capture geometry for surfaces eligible for persistence.
                    // The helper is a no-op when the current surface is not eligible.
                    shell::remember_current_geometry_if_eligible(window);
                }
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    // Close visible shell surfaces → hide instead of quitting.
                    if matches!(
                        shell::hide_to_tray_if_current(
                            window.app_handle(),
                            should_hide_close_request
                        ),
                        Ok(Some(_))
                    ) {
                        api.prevent_close();
                    }
                }
                _ => {}
            }
        })
        .build(context)
        .expect("failed to build CodexBar desktop shell")
        .run(move |_app, event| {
            cookie_signin::handle_run_event(&event);
            if matches!(event, tauri::RunEvent::Exit) {
                stay_awake::shutdown();
                http_server_controller_for_exit.shutdown();
                // Windows exits through `process::exit`, so the init guard's
                // Drop never runs; give queued reports a moment to send.
                codexbar::error_reporting::flush(std::time::Duration::from_secs(2));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_request_hides_tray_first_surfaces() {
        assert!(should_hide_close_request(SurfaceMode::TrayPanel));
        assert!(should_hide_close_request(SurfaceMode::PopOut));
        assert!(should_hide_close_request(SurfaceMode::Settings));
    }

    #[test]
    fn close_request_leaves_hidden_surface_alone() {
        assert!(!should_hide_close_request(SurfaceMode::Hidden));
    }

    #[test]
    fn menubar_launch_arg_opens_primary_window() {
        assert!(should_open_primary_window_from_args(["menubar"]));
        assert!(should_open_primary_window_from_args(["--tray-panel"]));
        assert!(should_open_primary_window_from_args(["/tray_panel"]));
    }

    #[test]
    fn unrelated_launch_args_do_not_open_primary_window() {
        assert!(!should_open_primary_window_from_args([
            "usage", "-p", "claude"
        ]));
        assert!(!should_reopen_primary_window_from_instance_args([
            "usage", "-p", "claude"
        ]));
        assert_eq!(
            launch_behavior(false, false, ["usage", "-p", "claude"]),
            LaunchBehavior {
                open_primary_window_at_start: false,
                suppress_blur_dismiss: false,
            }
        );
    }

    #[test]
    fn plain_desktop_launch_opens_unless_start_minimized() {
        assert_eq!(
            launch_behavior(false, false, std::iter::empty::<&str>()),
            LaunchBehavior {
                open_primary_window_at_start: true,
                suppress_blur_dismiss: false,
            }
        );
        assert_eq!(
            launch_behavior(false, false, [""]),
            LaunchBehavior {
                open_primary_window_at_start: true,
                suppress_blur_dismiss: false,
            }
        );
        assert_eq!(
            launch_behavior(false, false, ["  "]),
            LaunchBehavior {
                open_primary_window_at_start: true,
                suppress_blur_dismiss: false,
            }
        );
        assert_eq!(
            launch_behavior(false, true, std::iter::empty::<&str>()),
            LaunchBehavior {
                open_primary_window_at_start: false,
                suppress_blur_dismiss: false,
            }
        );
    }

    #[test]
    fn single_instance_plain_launch_reopens_primary_window() {
        assert!(should_reopen_primary_window_from_instance_args(
            std::iter::empty::<&str>()
        ));
        assert!(should_reopen_primary_window_from_instance_args([""]));
        assert!(should_reopen_primary_window_from_instance_args(["  "]));
        assert!(should_reopen_primary_window_from_instance_args(["menubar"]));
    }

    #[test]
    fn menubar_launch_does_not_suppress_blur_dismiss() {
        assert_eq!(
            launch_behavior(false, true, ["menubar"]),
            LaunchBehavior {
                open_primary_window_at_start: true,
                suppress_blur_dismiss: false,
            }
        );
    }

    #[test]
    fn automation_launch_opens_and_suppresses_blur_dismiss() {
        let launch = launch_behavior(true, true, std::iter::empty::<&str>());
        assert_eq!(
            launch,
            LaunchBehavior {
                open_primary_window_at_start: true,
                suppress_blur_dismiss: true,
            }
        );
        assert!(should_suppress_blur_dismiss(launch, false));
    }

    #[test]
    fn proof_mode_suppresses_blur_dismiss() {
        let launch = launch_behavior(false, true, std::iter::empty::<&str>());
        assert!(should_suppress_blur_dismiss(launch, true));
    }
}
