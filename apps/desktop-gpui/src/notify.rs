//! Usage toasts through the shared codexbar NotificationManager, as the
//! Tauri shell's commands/providers/notify.rs does after each refresh:
//! session thresholds plus depleted and restored, and weekly thresholds.
//! Not ported: identity-gap dedupe across accounts, limit-reset, predictive
//! pace and credential toasts, and quota hooks. Seeded data never toasts.

use codexbar::core::ProviderId;
use codexbar::notifications::NotificationManager;
use codexbar::settings::Settings;
use gpui::{App, Global};

use crate::model::{Lane, Provider};

struct Manager(NotificationManager);
impl Global for Manager {}

pub fn observe(providers: &[Provider], cx: &mut App) {
    if !cx.has_global::<Manager>() {
        cx.set_global(Manager(NotificationManager::new()));
    }
    let settings = Settings::load();
    let manager = &mut cx.global_mut::<Manager>().0;
    for p in providers.iter().filter(|p| p.error.is_none()) {
        let Some(id) = ProviderId::from_cli_name(&p.id) else {
            continue;
        };
        let account = p.email.as_deref().unwrap_or("");
        for (_, w, lane) in &p.windows {
            match lane {
                Lane::Primary => {
                    manager.check_session_lane(id, account, w.used, w.informational, &settings);
                }
                Lane::Secondary if !w.informational => {
                    manager.check_and_notify(id, account, "weekly", w.used, &settings);
                }
                _ => {}
            }
        }
    }
}
