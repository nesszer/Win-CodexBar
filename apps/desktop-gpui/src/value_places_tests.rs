//! Each provider's value must reach every GPUI place that shows it. These loop
//! over `ProviderId::all()`, so a new provider is covered without edits here.

use super::*;
use crate::model::RowKind;
use chrono::{DateTime, Duration, Utc};
use codexbar::core::{
    ProviderDisplayDetail, ProviderFetchResult, ProviderId, RateWindow, UsageSnapshot,
};
use codexbar::settings::Settings;

/// (providers, case, place): each listed miss is expected to stay. A listed
/// provider that no longer misses fails the test, so fixed entries must be removed.
const KNOWN_GAPS: &[(&[&str], &str, &str)] = &[];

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
                RowKind::Detail {
                    value, secondary, ..
                } => Some(match secondary {
                    Some(secondary) => format!("{value} {secondary}"),
                    None => value.clone(),
                }),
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
        let look = look(std::slice::from_ref(&p));
        crate::model::balance_row(&p, &look.display)
            .into_iter()
            .map(|row| row.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(labels("Nous Portal credits"), ["Top-up credits"]);
    assert!(labels("$12.34 total usable").is_empty());
    // A longer amount that starts with the balance is a different amount.
    assert_eq!(labels("$12.345 monthly grant"), ["Top-up credits"]);
}

fn info_result(details: Vec<ProviderDisplayDetail>) -> ProviderFetchResult {
    let headline = RateWindow::informational("$5.00");
    ProviderFetchResult::new(UsageSnapshot::new(headline), "test").with_display_details(details)
}

fn look_for(provider: &Provider, settings: &Settings, compact: bool, hide: bool) -> Look {
    let mut display = Display::from_settings(settings, std::slice::from_ref(provider));
    display.compact_overview = compact;
    Look {
        theme: Default::default(),
        display,
        now: now(),
        overview: compact,
        all_accounts: false,
        hide_personal_info: hide,
        ask_error_reports: false,
        keep_height: false,
    }
}

fn detail_row(title: &str) -> ProviderDisplayDetail {
    ProviderDisplayDetail::new(title, title, "value").expect("valid detail")
}

#[test]
fn compact_overview_hides_details_beside_a_meter_and_shows_them_without_one() {
    let detail = || ProviderDisplayDetail::new("probe", "Probe detail", "42 probes").unwrap();
    let settings = Settings::default();

    let metered_provider = provider(
        ProviderId::Ollama,
        metered().with_display_detail(Some(detail())),
    );
    let rows = rows_of(
        &metered_provider,
        &look_for(&metered_provider, &settings, true, false),
    );
    assert!(
        !rows
            .iter()
            .any(|row| matches!(&row.kind, RowKind::Detail { .. })),
        "compact Overview with a meter hides details"
    );

    let info_provider = provider(ProviderId::Ollama, info_result(vec![detail()]));
    let rows = rows_of(
        &info_provider,
        &look_for(&info_provider, &settings, true, false),
    );
    assert!(
        rows.iter()
            .any(|row| row.label == "Probe detail" && matches!(&row.kind, RowKind::Detail { .. })),
        "compact Overview without a meter shows details"
    );
}

#[test]
fn a_hidden_detail_title_is_not_drawn() {
    let mut settings = Settings::default();
    settings.set_hidden_usage_item_ids(
        ProviderId::Ollama,
        vec![format!(
            "{}Probe detail",
            codexbar::settings::USAGE_ITEM_DETAIL_SECTION_PREFIX
        )],
    );
    let p = provider(
        ProviderId::Ollama,
        info_result(vec![detail_row("Probe detail")]),
    );
    let rows = rows_of(&p, &look_for(&p, &settings, false, false));
    assert!(!rows.iter().any(|row| row.label == "Probe detail"));
}

#[test]
fn the_balance_detail_is_drawn_once() {
    let detail = ProviderDisplayDetail::new("top-up-credits", "Top-up credits", "$12.34");
    let result = ProviderFetchResult::new(
        UsageSnapshot::new(RateWindow::informational("Nous Portal credits")),
        "test",
    )
    .with_display_detail(detail);
    let p = provider(ProviderId::Nous, result);
    let rows = rows_of(&p, &look_for(&p, &Settings::default(), false, false));
    let matching: Vec<_> = rows
        .iter()
        .filter(|row| row.label == "Top-up credits")
        .collect();
    assert_eq!(matching.len(), 1, "{rows:?}");
    assert!(matches!(&matching[0].kind, RowKind::Detail { .. }));
}

fn shown_value(row: &Row) -> Option<&str> {
    match &row.kind {
        RowKind::Info { primary, .. } => Some(primary),
        RowKind::Detail { value, .. } => Some(value),
        _ => None,
    }
}

#[test]
fn a_hidden_lumo_headline_and_matching_detail_draw_the_balance_once() {
    let headline = RateWindow::informational("12 credits").hidden_on_card();
    let detail = ProviderDisplayDetail::new("balance", "Balance", "12 credits").unwrap();
    let result = ProviderFetchResult::new(UsageSnapshot::new(headline), "test")
        .with_display_detail(Some(detail));
    let p = provider(ProviderId::Lumo, result);
    let rows = rows_of(&p, &look(std::slice::from_ref(&p)));
    let count = rows
        .iter()
        .filter(|row| shown_value(row) == Some("12 credits"))
        .count();
    assert_eq!(count, 1, "{rows:?}");
}

#[test]
fn a_breakdown_with_other_values_keeps_the_deepseek_balance_row() {
    let headline = RateWindow::informational("$12.34").hidden_on_card();
    let paid = ProviderDisplayDetail::new("paid", "Paid", "$10.00").unwrap();
    let granted = ProviderDisplayDetail::new("granted", "Granted", "$2.34").unwrap();
    let result = ProviderFetchResult::new(UsageSnapshot::new(headline), "test")
        .with_display_details(vec![paid, granted]);
    let p = provider(ProviderId::DeepSeek, result);
    let rows = rows_of(&p, &look(std::slice::from_ref(&p)));
    assert!(
        rows.iter().any(|row| shown_value(row) == Some("$12.34")),
        "{rows:?}"
    );
}

#[test]
fn next_detail_deadline_picks_the_earliest_future_deadline() {
    let now = now();
    let past = now - Duration::seconds(5);
    let later = now + Duration::seconds(30);
    let sooner = now + Duration::seconds(10);
    let with_deadline = |at: DateTime<Utc>| {
        let detail = detail_row("Temporary").with_hides_at(at);
        provider(ProviderId::Ollama, info_result(vec![detail]))
    };
    let providers = vec![
        with_deadline(later),
        with_deadline(past),
        with_deadline(sooner),
    ];
    assert_eq!(next_detail_deadline(&providers, now), Some(sooner));
    assert_eq!(next_detail_deadline(&providers[..1], now), Some(later));
    assert_eq!(next_detail_deadline(&providers[1..2], now), None);
    let no_details = provider(ProviderId::Ollama, info_result(Vec::new()));
    assert_eq!(next_detail_deadline(&[no_details], now), None);
}

#[test]
fn a_detail_row_past_hides_at_is_not_drawn() {
    let past = now() - Duration::seconds(1);
    let detail = ProviderDisplayDetail::new("expired", "Expired detail", "old")
        .unwrap()
        .with_hides_at(past);
    let p = provider(ProviderId::Ollama, info_result(vec![detail]));
    let rows = rows_of(&p, &look_for(&p, &Settings::default(), false, false));
    assert!(!rows.iter().any(|row| row.label == "Expired detail"));
}

#[test]
fn hide_personal_info_redacts_emails_in_details() {
    let detail =
        ProviderDisplayDetail::new("account", "Account a@example.com", "owner a@example.com")
            .unwrap()
            .with_section_title("Team a@example.com")
            .unwrap()
            .with_secondary_value("b@example.com")
            .unwrap();
    let p = provider(ProviderId::Ollama, info_result(vec![detail]));
    let rows = rows_of(&p, &look_for(&p, &Settings::default(), false, true));
    let detail = rows
        .iter()
        .find_map(|row| match &row.kind {
            RowKind::Detail {
                section,
                value,
                secondary,
                ..
            } => Some((
                row.label.as_str(),
                section.as_deref(),
                value.as_str(),
                secondary.as_deref(),
            )),
            _ => None,
        })
        .expect("detail row");
    assert_eq!(detail.0, "Account");
    assert_eq!(detail.1, Some("Team"));
    assert_eq!(detail.2, "owner Hidden");
    assert_eq!(detail.3, Some("Hidden"));
    for text in [
        detail.0,
        detail.1.unwrap_or(""),
        detail.2,
        detail.3.unwrap_or(""),
    ] {
        assert!(!text.contains('@'), "{text}");
    }
}

#[test]
fn section_caption_shows_only_on_the_first_row_of_a_group() {
    let details = vec![
        detail_row("A").with_section_title("Group").unwrap(),
        detail_row("B").with_section_title("Group").unwrap(),
        detail_row("C").with_section_title("Other").unwrap(),
    ];
    let p = provider(ProviderId::Ollama, info_result(details));
    let rows = rows_of(&p, &look_for(&p, &Settings::default(), false, false));
    let sections: Vec<(&str, Option<&str>)> = rows
        .iter()
        .filter_map(|row| match &row.kind {
            RowKind::Detail { section, .. } => Some((row.label.as_str(), section.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(
        sections,
        vec![("A", Some("Group")), ("B", None), ("C", Some("Other"))]
    );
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
