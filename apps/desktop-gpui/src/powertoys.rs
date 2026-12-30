//! PowerToys status pipe: the Tauri shell's `\\.\pipe\WinCodexBar.Status`
//! JSON snapshot, written on each connection.

use std::{collections::HashSet, sync::Mutex, time::Duration};

use codexbar::local_usage_summary::{
    cached_provider_local_usage_summary, load_provider_local_usage_summary,
    store_local_usage_summary,
};
use serde_json::{Value, json};
use tokio::{io::AsyncWriteExt, net::windows::named_pipe::ServerOptions};

use crate::model::{Lane, Provider, RateWindow};

const PIPE: &str = r"\\.\pipe\WinCodexBar.Status";
/// How often every provider's local usage is scanned again.
const RESCAN_EVERY: Duration = Duration::from_secs(300);
/// How often the worker looks for providers it has not scanned yet.
const LOOK_EVERY: Duration = Duration::from_secs(2);
static PROVIDERS: Mutex<Vec<Provider>> = Mutex::new(Vec::new());

pub fn publish(p: &[Provider]) {
    if let Ok(mut s) = PROVIDERS.lock() {
        *s = p.to_vec();
    }
}

fn current() -> Vec<Provider> {
    PROVIDERS.lock().map(|p| p.clone()).unwrap_or_default()
}

fn window(w: &RateWindow) -> Value {
    json!({
        "usedPercent": w.used,
        "remainingPercent": w.remaining,
        "windowMinutes": w.minutes.map(|m| m as u32),
        "resetsAt": w.resets_at.map(|t| t.to_rfc3339()),
        "resetDescription": w.reset,
        "isExhausted": w.exhausted,
        "isInformational": w.informational,
        "descriptionIsDetail": w.description_is_detail,
        "reservePercent": null,
        "reserveDescription": null,
        "reserveWillLastToReset": false,
        "reserveEtaSeconds": null,
        "pace": null,
        "monthlyLimitBlock": null
    })
}

/// "Today $1.50", or "Today ≥$1.50" when the cost comes from a partial scan.
fn today_part(cost: f64, lower_bound: bool) -> String {
    let mark = if lower_bound { "\u{2265}" } else { "" };
    format!("Today {mark}${cost:.2}")
}

fn provider(p: &Provider) -> Value {
    let find = |l: Lane| p.windows.iter().chain(&p.hidden_windows).find(|w| w.2 == l);
    let (a, b) = (find(Lane::Primary), find(Lane::Secondary));
    let u = cached_provider_local_usage_summary(&p.id);
    let today = u.as_ref().and_then(|u| u.today_cost);
    let mut parts = Vec::new();
    if let Some((l, w, _)) = b {
        parts.push(format!("{l} {}%", w.used.round()));
    }
    if let Some(c) = today {
        parts.push(today_part(
            c,
            u.as_ref().is_some_and(|u| u.today_cost_is_lower_bound()),
        ));
    }
    let subtitle = if parts.is_empty() {
        a.and_then(|w| w.1.reset.clone())
    } else {
        Some(parts.join(" · "))
    };
    let status = if p.error.is_some() {
        "error".to_string()
    } else {
        let pct = a.map_or(0.0, |w| w.1.used).round();
        format!("{pct}%")
    };
    let updated = p
        .updated_at
        .and_then(|s| chrono::DateTime::from_timestamp(s as i64, 0))
        .unwrap_or_else(chrono::Utc::now)
        .to_rfc3339();
    json!({
        "id": p.id,
        "name": p.name,
        "statusText": status,
        "subtitle": subtitle,
        "primaryLabel": a.map(|w| &w.0),
        "primary": a.map_or_else(
            || json!({"usedPercent": 0.0, "remainingPercent": 100.0}),
            |w| window(&w.1)
        ),
        "secondaryLabel": b.map(|w| &w.0),
        "secondary": b.map(|w| window(&w.1)),
        "todayCost": today,
        "thirtyDayCost": u.as_ref().and_then(|u| u.thirty_day_cost),
        "latestTokens": u.as_ref().and_then(|u| u.latest_tokens),
        "thirtyDayTokens": u.as_ref().and_then(|u| u.thirty_day_tokens),
        "topModel": u.as_ref().and_then(|u| u.top_model.clone()),
        "updatedAt": updated,
        "error": p.error
    })
}

fn snapshot() -> Value {
    json!({
        "version": 1,
        "updatedAt": chrono::Utc::now().to_rfc3339(),
        "providers": current().iter().map(provider).collect::<Vec<_>>()
    })
}

/// Runs `scan` for each provider that is not in `scanned` yet.
fn scan_new(scanned: &mut HashSet<String>, providers: &[Provider], mut scan: impl FnMut(&str)) {
    for p in providers {
        if scanned.insert(p.id.clone()) {
            scan(&p.id);
        }
    }
}

pub fn start() {
    if !codexbar::settings::Settings::load().powertoys_status_pipe_enabled {
        return;
    }
    std::thread::spawn(|| {
        loop {
            // Providers show up one by one while the first refresh runs.
            let mut scanned = HashSet::new();
            for _ in 0..RESCAN_EVERY.as_secs() / LOOK_EVERY.as_secs() {
                scan_new(&mut scanned, &current(), |id| {
                    if let Some(s) = load_provider_local_usage_summary(id) {
                        store_local_usage_summary(id, Some(s));
                    }
                });
                std::thread::sleep(LOOK_EVERY);
            }
        }
    });
    std::thread::spawn(|| {
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            rt.block_on(serve());
        }
    });
}

async fn serve() {
    loop {
        let Ok(mut server) = ServerOptions::new().create(PIPE) else {
            tokio::time::sleep(Duration::from_secs(2)).await;
            continue;
        };
        if server.connect().await.is_err() {
            continue;
        }
        tokio::spawn(async move {
            let mut body = serde_json::to_vec(&snapshot()).unwrap_or_default();
            body.push(b'\n');
            let _ = server.write_all(&body).await;
            let _ = server.flush().await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::core::ProviderStateKind;

    fn sample(error: Option<&str>) -> Provider {
        Provider {
            hidden_windows: Vec::new(),
            id: "claude".into(),
            name: "Claude".into(),
            plan: Some("Pro".into()),
            email: Some("user@example.com".into()),
            updated_at: None,
            error: error.map(str::to_string),
            pace_authoritative: true,
            windows: vec![(
                "Session".into(),
                RateWindow {
                    used: 25.0,
                    remaining: 75.0,
                    minutes: Some(300.0),
                    reset: Some("in 1h".into()),
                    resets_at: None,
                    regenerates: false,
                    hidden: false,
                    informational: false,
                    exhausted: false,
                    extra_id: None,
                    pace: None,
                    description_is_detail: false,
                    usage_known: true,
                    daily_target: None,
                    block: None,
                },
                Lane::Primary,
            )],
            source_label: String::new(),
            cost: None,
            error_state: ProviderStateKind::Ready,
            token_account_id: None,
            organization: None,
            account_identity: None,
            balance_text: None,
            balance_label: None,
            has_successful_claude_cli_quota: false,
            retained: false,
            display_details: Vec::new(),
        }
    }

    #[test]
    fn providers_that_arrive_later_are_scanned_once() {
        let first = sample(None);
        let mut second = sample(None);
        second.id = "codex".into();
        let mut scanned = HashSet::new();
        let mut scans = Vec::new();
        for list in [
            vec![],
            vec![first.clone()],
            vec![first.clone(), second.clone()],
            vec![first, second],
        ] {
            scan_new(&mut scanned, &list, |id| scans.push(id.to_string()));
        }
        assert_eq!(scans, ["claude", "codex"]);
    }

    #[test]
    fn today_part_marks_lower_bound() {
        assert_eq!(today_part(1.5, true), "Today \u{2265}$1.50");
        assert_eq!(today_part(1.5, false), "Today $1.50");
    }

    #[test]
    fn serialized_provider_omits_plan_and_email() {
        let value = provider(&sample(None));
        let text = value.to_string();
        assert!(!text.contains("planName"));
        assert!(!text.contains("accountEmail"));
        assert!(!text.contains("Pro"));
        assert!(!text.contains("user@example.com"));
        assert_eq!(value["statusText"], "25%");
    }

    #[test]
    fn lane_hidden_on_the_card_still_reports_usage() {
        let mut p = sample(None);
        let shown = provider(&p);
        p.hidden_windows = std::mem::take(&mut p.windows);
        let hidden = provider(&p);
        assert!(!hidden["primaryLabel"].is_null());
        assert_eq!(hidden["primary"], shown["primary"]);
        assert_eq!(hidden["statusText"], shown["statusText"]);
    }

    #[test]
    fn error_provider_reports_error_status() {
        let value = provider(&sample(Some("boom")));
        assert_eq!(value["statusText"], "error");
    }
}
