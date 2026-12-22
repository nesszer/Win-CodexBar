//! Stay Awake scheduler: keeps Windows from idle-sleeping while a local agent
//! (Codex, Claude, Pi/OMP) process is running. Port of the Tauri `stay_awake.rs`.
//!
//! While `stay_awake_enabled` is on, a local-only process scan runs every 30
//! seconds on its own thread. The policy lives in `codexbar::power_assertion`.
//! The setting reaches the controller through [`settings_changed`] (every save
//! of the setting goes through `SettingsWindow::update`) and once at startup.

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use codexbar::agent_sessions::LocalAgentSessionScanner;
use codexbar::power_assertion::{StayAwake, SystemPowerAssertion};
use codexbar::settings::Settings;
use tokio::sync::Notify;

const SCAN_INTERVAL: Duration = Duration::from_secs(30);

type Controller = StayAwake<SystemPowerAssertion>;

static CONTROLLER: OnceLock<Mutex<Controller>> = OnceLock::new();
static WAKE: Notify = Notify::const_new();

fn controller() -> MutexGuard<'static, Controller> {
    CONTROLLER
        .get_or_init(|| Mutex::new(StayAwake::new(SystemPowerAssertion::new())))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Apply a saved change: turning Stay Awake off releases right away, turning it
/// on triggers a scan without waiting for the next interval.
pub fn settings_changed(enabled: bool) {
    controller().set_enabled(enabled);
    if enabled {
        WAKE.notify_one();
    }
}

/// On quit: release a held wake lock and refuse later acquires (Tauri's
/// `stay_awake::shutdown`).
pub fn shutdown() {
    controller().shutdown();
}

/// Read the setting once and start the scan loop on its own thread.
pub fn install() {
    controller().set_enabled(Settings::load().stay_awake_enabled);
    std::thread::spawn(|| {
        // TODO: switch to tracing::warn once desktop-gpui depends on tracing.
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
        {
            Ok(runtime) => runtime,
            Err(error) => {
                eprintln!("stay awake: runtime: {error}");
                return;
            }
        };
        runtime.block_on(async {
            loop {
                scan_once();
                // Sleep one interval, or wake early when the setting is turned on.
                tokio::time::timeout(SCAN_INTERVAL, WAKE.notified())
                    .await
                    .ok();
            }
        });
    });
}

fn scan_once() {
    if !controller().is_enabled() {
        return;
    }
    match LocalAgentSessionScanner::has_live_agent_process() {
        // The controller drops this result if the setting was turned off while
        // the scan was running.
        Ok(live) => {
            controller().observe(live);
        }
        Err(error) => eprintln!("stay awake: process scan failed: {error}"),
    }
}
