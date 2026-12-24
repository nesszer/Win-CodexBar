//! Each provider's value must reach every place the Tauri snapshot feeds. These
//! loop over `ProviderId::all()`, so a new provider is covered without edits here.

use super::ProviderUsageSnapshot;
use crate::tray_presentation::metric_status_label;
use chrono::{DateTime, Duration, Utc};
use codexbar::core::{
    ProviderDisplayDetail, ProviderFetchResult, ProviderId, RateWindow, UsageSnapshot,
};
use codexbar::providers::instantiate_provider;
use codexbar::settings::{Language, Settings};

fn short(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" | ")
        .chars()
        .take(160)
        .collect()
}

fn has_balance(id: ProviderId) -> bool {
    id.is_balance_only() || !id.balance_display_detail_ids().is_empty()
}

/// The real time: some places read the clock themselves, so a fixed date would
/// put the reset in the past one day.
fn now() -> DateTime<Utc> {
    Utc::now()
}

fn metered() -> ProviderFetchResult {
    let window = RateWindow {
        window_minutes: Some(300),
        resets_at: Some(now() + Duration::hours(2)),
        ..RateWindow::new(37.0)
    };
    ProviderFetchResult::new(UsageSnapshot::new(window), "test")
}

/// The amount sits only where each place must read it: the headline of a
/// balance-only provider, or the declared detail row of any other.
fn balance(id: ProviderId) -> ProviderFetchResult {
    let headline = if id.is_balance_only() {
        "$12.34"
    } else {
        "Portal credits"
    };
    let headline = RateWindow::informational(headline)
        .hidden_on_card()
        .with_description_as_detail();
    let detail = id
        .balance_display_detail_ids()
        .first()
        .and_then(|key| ProviderDisplayDetail::new(*key, "Balance", "$12.34"));
    ProviderFetchResult::new(UsageSnapshot::new(headline), "test").with_display_detail(detail)
}

fn probe() -> ProviderFetchResult {
    metered().with_display_detail(ProviderDisplayDetail::new(
        "probe",
        "Probe detail",
        "42 probes",
    ))
}

fn snapshot(id: ProviderId, result: &ProviderFetchResult) -> ProviderUsageSnapshot {
    let metadata = instantiate_provider(id).metadata().clone();
    ProviderUsageSnapshot::from_fetch_result_at(id, &metadata, result, None, None, now())
}

#[test]
fn every_provider_value_reaches_every_tauri_place() {
    let settings = Settings::default();
    let mut misses: Vec<String> = Vec::new();
    let mut check =
        |name: &str, case: &str, place: &str, expected: &str, got: &str, shown: bool| {
            if !shown {
                misses.push(format!(
                    "{name} / {case} / {place}: expected \"{expected}\", got \"{}\"",
                    short(got)
                ));
            }
        };
    for &id in ProviderId::all() {
        let name = id.cli_name();
        let snap = snapshot(id, &metered());
        let json = serde_json::to_string(&snap).expect("snapshot serializes");
        let label = metric_status_label(&snap, &settings, Language::English, None);
        check(
            name,
            "metered",
            "tauri snapshot",
            "37.0",
            &json,
            snap.primary.used_percent == 37.0,
        );
        check(
            name,
            "metered",
            "tauri metric label",
            "37 or 63",
            &label,
            label.contains("37%") || label.contains("63%"),
        );

        if has_balance(id) {
            let snap = snapshot(id, &balance(id));
            let json = serde_json::to_string(&snap).expect("snapshot serializes");
            let label = metric_status_label(&snap, &settings, Language::English, None);
            check(
                name,
                "balance",
                "tauri snapshot",
                "$12.34",
                &json,
                // The overview and grid read balance_text; other providers send the detail row.
                if id.is_balance_only() {
                    snap.balance_text.as_deref() == Some("$12.34")
                } else {
                    json.contains("$12.34")
                },
            );
            check(
                name,
                "balance",
                "tauri metric label",
                "$12.34",
                &label,
                label.contains("$12.34"),
            );
        }

        let snap = snapshot(id, &probe());
        let json = serde_json::to_string(&snap).expect("snapshot serializes");
        check(
            name,
            "detail",
            "tauri snapshot",
            "42 probes",
            &json,
            json.contains("42 probes"),
        );
    }
    assert!(misses.is_empty(), "{}", misses.join("\n"));
}
