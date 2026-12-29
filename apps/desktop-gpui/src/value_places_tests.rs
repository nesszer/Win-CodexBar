//! Each provider's value must reach every GPUI place that shows it. These loop
//! over `ProviderId::all()`, so a new provider is covered without edits here.

use super::*;
use crate::model::RowKind;
use chrono::{DateTime, Duration, Utc};
use codexbar::core::{
    ProviderDisplayDetail, ProviderFetchResult, ProviderId, RateWindow, UsageSnapshot,
};
use codexbar::settings::Settings;

const ANY_PROVIDER: &[&str] = &["*"];

/// (providers, case, place): each listed miss is expected to stay. A listed
/// provider that no longer misses fails the test, so fixed entries must be removed.
const KNOWN_GAPS: &[(&[&str], &str, &str)] = &[
    // Display details are not carried into the GPUI Provider: to_provider
    // (apps/desktop-gpui/src/live.rs:140) never reads them.
    (ANY_PROVIDER, "detail", "gpui flyout"),
];

const PLACES: [&str; 3] = ["gpui flyout", "gpui tray", "gpui float bar"];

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

fn look(providers: &[Provider]) -> Look {
    Look {
        theme: Default::default(),
        display: Display::from_settings(&Settings::default(), providers),
        now: now(),
        overview: false,
        all_accounts: false,
        hide_personal_info: false,
        ask_error_reports: false,
        keep_height: false,
    }
}

fn provider(id: ProviderId, result: ProviderFetchResult) -> Provider {
    crate::live::to_provider(id, Ok(result), None, now())
}

/// Value text for the flyout (percent, balance and detail values, no Debug output),
/// the tray status line with the provider enabled, and the float bar labels.
fn place_texts(id: ProviderId, result: ProviderFetchResult) -> [String; 3] {
    let p = provider(id, result);
    let rows = rows_of(&p, &look(std::slice::from_ref(&p)));
    let flyout = rows
        .iter()
        .flat_map(|r| {
            let info = match &r.kind {
                RowKind::Info { primary, .. } => Some(primary.clone()),
                _ => None,
            };
            [info, r.percent_text.clone(), r.detail_text.clone()]
        })
        .flatten()
        .collect::<Vec<_>>()
        .join(" | ");
    let settings = Settings {
        enabled_providers: std::iter::once(id.cli_name().to_string()).collect(),
        ..Settings::default()
    };
    let tray = crate::tray_plan::resolve(&settings, std::slice::from_ref(&p))
        .status_rows
        .iter()
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    let float = crate::floatbar::value_place_labels(&p).join(" | ");
    [flyout, tray, float]
}

#[test]
fn every_provider_value_reaches_every_gpui_place() {
    let cases: [(&str, &[&str]); 2] = [("metered", &["37%", "63%"]), ("balance", &["$12.34"])];
    // (provider, case, place, message)
    let mut misses: Vec<(String, &str, &str, String)> = Vec::new();
    for &id in ProviderId::all() {
        let name = id.cli_name();
        for (case, wanted) in cases {
            if case == "balance" && !has_balance(id) {
                continue;
            }
            let result = if case == "metered" {
                metered()
            } else {
                balance(id)
            };
            for (&place, text) in PLACES.iter().zip(place_texts(id, result)) {
                if !wanted.iter().any(|w| text.contains(w)) {
                    let message = format!(
                        "{name} / {case} / {place}: expected \"{}\", got \"{}\"",
                        wanted.join("\" or \""),
                        short(&text)
                    );
                    misses.push((name.to_string(), case, place, message));
                }
            }
        }
        let flyout = place_texts(id, probe())[0].clone();
        if !flyout.contains("42 probes") {
            let message = format!(
                "{name} / detail / gpui flyout: expected \"42 probes\", got \"{}\"",
                short(&flyout)
            );
            misses.push((name.to_string(), "detail", "gpui flyout", message));
        }
    }

    let mut problems: Vec<String> = misses
        .iter()
        .filter(|(provider, case, place, _)| {
            !KNOWN_GAPS.iter().any(|(providers, gap_case, gap_place)| {
                gap_case == case
                    && gap_place == place
                    && (providers.contains(&"*") || providers.contains(&provider.as_str()))
            })
        })
        .map(|miss| miss.3.clone())
        .collect();
    for (providers, case, place) in KNOWN_GAPS {
        for provider in providers.iter() {
            let still_missing = misses.iter().any(|(name, miss_case, miss_place, _)| {
                miss_case == case && miss_place == place && (*provider == "*" || name == provider)
            });
            if !still_missing {
                problems.push(format!(
                    "known gap no longer happens: {provider} / {case} / {place}"
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn a_detail_balance_keeps_its_title_and_never_replaces_a_meter() {
    let detail = || ProviderDisplayDetail::new("remaining", "Remaining", "$12.34");
    let headline = RateWindow::informational("$5.00 / $0.00").hidden_on_card();
    let result = ProviderFetchResult::new(UsageSnapshot::new(headline), "test")
        .with_display_detail(detail());
    let p = provider(ProviderId::TrustedRouter, result);
    let rows = rows_of(&p, &look(std::slice::from_ref(&p)));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].label, "Remaining");

    let p = provider(
        ProviderId::TrustedRouter,
        metered().with_display_detail(detail()),
    );
    assert_eq!(p.balance(), None);
}

#[test]
fn a_visible_text_headline_gets_a_balance_row_only_when_it_lacks_the_amount() {
    let labels = |headline: &str| {
        let detail = ProviderDisplayDetail::new("top-up-credits", "Top-up credits", "$12.34");
        let usage = UsageSnapshot::new(RateWindow::informational(headline));
        let result = ProviderFetchResult::new(usage, "test").with_display_detail(detail);
        let p = provider(ProviderId::Nous, result);
        rows_of(&p, &look(std::slice::from_ref(&p)))
            .into_iter()
            .skip(1)
            .map(|row| row.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(labels("Nous Portal credits"), ["Top-up credits"]);
    assert!(labels("$12.34 total usable").is_empty());
    // A longer amount that starts with the balance is a different amount.
    assert_eq!(labels("$12.345 monthly grant"), ["Top-up credits"]);
}

/// The panel texts built in main.rs: the spend line, its period and a pending account.
#[test]
fn panel_only_texts_follow_the_language() {
    let spend = Spend {
        period: "30d".into(),
        total: None,
        included: 2,
        considered: 3,
        lower_bound: false,
    };
    let pending = crate::live::pending_provider(ProviderId::Codex);
    let texts = |lang| {
        [
            spend_coverage(&spend, lang),
            error_text(&pending, lang).unwrap(),
        ]
    };
    let [coverage, error] = texts(Language::English);
    assert_eq!(
        coverage,
        "2 of 3 providers have spend · local/provider estimates"
    );
    assert_eq!(Some(error.as_str()), pending.error.as_deref());
    for lang in Language::all() {
        if *lang != Language::English {
            let [a, b] = texts(*lang);
            assert!(a != coverage && b != error, "{lang:?}");
        }
    }
    assert_eq!(floatbar::period_label("30d", Language::Chinese), "30 天");
    assert_eq!(floatbar::period_label("30d", Language::English), "30d");
}
