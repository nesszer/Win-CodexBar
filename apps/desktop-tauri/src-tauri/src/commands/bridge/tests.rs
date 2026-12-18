use super::*;

fn snapshot_window_with(
    used_percent: f64,
    window_minutes: Option<u32>,
    resets_at: Option<chrono::DateTime<chrono::Utc>>,
    reset_description: Option<String>,
) -> RateWindowSnapshot {
    RateWindowSnapshot {
        used_percent,
        remaining_percent: 100.0 - used_percent,
        window_minutes,
        resets_at: resets_at.map(|dt| dt.to_rfc3339()),
        reset_description,
        ..Default::default()
    }
}

#[test]
fn tray_status_prefers_relative_reset_countdown() {
    let window = snapshot_window_with(
        13.0,
        Some(300),
        Some(chrono::Utc::now() + chrono::Duration::minutes(125)),
        Some("Jun 10 at 3:00PM".to_string()),
    );

    let label = compact_tray_status_label(&window, Language::English, true, true);

    assert!(label.starts_with("13% used • Resets in 2h "));
    assert!(label.ends_with('m'));
    assert!(!label.contains("Jun 10"));
}

#[test]
fn tray_status_normalizes_fallback_reset_description() {
    let window = snapshot_window_with(8.0, Some(300), None, Some("2h 05m".to_string()));

    assert_eq!(
        compact_tray_status_label(&window, Language::English, true, true),
        "8% used • Resets in 2h 05m"
    );
}

#[test]
fn tray_status_countdown_minutes_are_not_zero_padded() {
    // 30 seconds of slack keeps the floored minute count at 125 even when the
    // test runs a few seconds after the timestamp is taken.
    let resets_at =
        chrono::Utc::now() + chrono::Duration::minutes(125) + chrono::Duration::seconds(30);
    let window = snapshot_window_with(13.0, Some(300), Some(resets_at), None);

    assert_eq!(
        compact_tray_status_label(&window, Language::English, true, true),
        "13% used • Resets in 2h 5m"
    );
}

#[test]
fn credit_balance_detail_crosses_the_bridge_and_is_not_a_reset_phrase() {
    let rw = RateWindow::with_details(25.0, None, None, Some("750 / 1000 credits left".into()))
        .with_description_as_detail();
    let window = RateWindowSnapshot::from_rate_window(&rw);

    assert!(window.description_is_detail);
    assert_eq!(
        window.reset_description.as_deref(),
        Some("750 / 1000 credits left")
    );
    let json = serde_json::to_value(&window).unwrap();
    assert_eq!(json["descriptionIsDetail"], true);
    assert_eq!(
        compact_tray_status_label(&window, Language::English, true, true),
        "25% used"
    );

    let plain = RateWindowSnapshot::from_rate_window(&RateWindow::new(10.0));
    let json = serde_json::to_value(&plain).unwrap();
    assert_eq!(json["descriptionIsDetail"], false);
}

#[test]
fn japanese_tray_status_label_has_no_english_reset_text() {
    use codexbar::settings::Language;

    let window = snapshot_window_with(
        13.0,
        Some(300),
        Some(chrono::Utc::now() + chrono::Duration::minutes(125)),
        None,
    );

    let label = compact_tray_status_label(&window, Language::Japanese, true, true);

    assert!(label.contains("リセットまで"), "{label}");
    assert!(!label.to_ascii_lowercase().contains("resets in"), "{label}");
    assert!(label.contains("13%"), "{label}");
}

#[test]
fn japanese_tray_status_strips_english_fallback_reset_prefix() {
    use codexbar::settings::Language;

    let window = snapshot_window_with(8.0, Some(300), None, Some("Resets in 2h 05m".to_string()));

    let label = compact_tray_status_label(&window, Language::Japanese, true, true);

    assert!(label.contains("リセットまで"), "{label}");
    assert!(!label.to_ascii_lowercase().contains("resets in"), "{label}");
    assert!(label.contains("2時間 05分"), "{label}");
}

#[test]
fn tray_status_label_names_remaining_or_used_percent() {
    let window = snapshot_window_with(13.0, Some(300), None, None);

    assert_eq!(
        compact_tray_status_label(&window, Language::English, false, true),
        "87% left"
    );
    assert_eq!(
        compact_tray_status_label(&window, Language::English, true, true),
        "13% used"
    );
    assert_eq!(
        compact_tray_status_label(&window, Language::Japanese, false, true),
        "87% 残り"
    );

    let exhausted = RateWindowSnapshot {
        is_exhausted: true,
        ..snapshot_window_with(100.0, Some(300), None, None)
    };
    assert_eq!(
        compact_tray_status_label(&exhausted, Language::English, false, true),
        "0% left"
    );
}

#[test]
fn secondary_label_key_crosses_the_bridge_only_when_the_provider_sets_it() {
    let now = chrono::Utc::now();
    let monthly = || {
        RateWindow::with_details(
            25.0,
            Some(43_200),
            Some(now + chrono::Duration::days(9)),
            None,
        )
    };
    let bridge = |id: ProviderId, usage: codexbar::core::UsageSnapshot| {
        let metadata = codexbar::providers::instantiate_provider(id)
            .metadata()
            .clone();
        let result = ProviderFetchResult::new(usage, "web");
        serde_json::to_value(ProviderUsageSnapshot::from_fetch_result(
            id, &metadata, &result, None, None,
        ))
        .unwrap()
    };

    let notion = bridge(
        ProviderId::Notion,
        codexbar::core::UsageSnapshot::new(monthly())
            .with_secondary(monthly())
            .with_secondary_label_key(codexbar::locale::LocaleKey::ProviderLabelMonthly),
    );
    assert_eq!(notion["secondaryLabelKey"], "ProviderLabelMonthly");
    assert_eq!(notion["secondaryLabel"], "Monthly");

    let augment = bridge(
        ProviderId::Augment,
        codexbar::core::UsageSnapshot::new(monthly()).with_secondary(monthly()),
    );
    assert!(augment.get("secondaryLabelKey").is_none());
    assert_eq!(augment["secondaryLabel"], "Monthly");
}

#[test]
fn provider_card_wording_crosses_the_bridge() {
    let regen =
        RateWindowSnapshot::from_rate_window(&RateWindow::new(10.0).with_regenerating_reset());
    let hidden = RateWindowSnapshot::from_rate_window(
        &RateWindow::informational("Balance: $1.00").hidden_on_card(),
    );
    let regen_json = serde_json::to_value(&regen).unwrap();
    let hidden_json = serde_json::to_value(&hidden).unwrap();
    assert_eq!(regen_json["resetRegenerates"], true);
    assert!(regen_json.get("hiddenOnCard").is_none());
    assert_eq!(hidden_json["hiddenOnCard"], true);
    assert!(hidden_json.get("isPlaceholder").is_none());
    let placeholder = serde_json::to_value(RateWindowSnapshot::from_rate_window(
        &RateWindow::no_active_session(),
    ))
    .unwrap();
    assert_eq!(placeholder["isPlaceholder"], true);
    assert!(hidden_json.get("resetRegenerates").is_none());

    let metadata = codexbar::providers::instantiate_provider(ProviderId::LithosAI)
        .metadata()
        .clone();
    let cost = codexbar::core::CostSnapshot::new(0.0, "USD", "Prepaid credits")
        .with_balance(4.0)
        .with_card_title(codexbar::locale::LocaleKey::CreditsTitle);
    let result = codexbar::core::ProviderFetchResult::new(
        codexbar::core::UsageSnapshot::new(RateWindow::new(0.0)),
        "web",
    )
    .with_cost(cost);
    let snapshot = ProviderUsageSnapshot::from_fetch_result(
        ProviderId::LithosAI,
        &metadata,
        &result,
        None,
        None,
    );
    let json = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(json["cost"]["titleKey"], "CreditsTitle");

    let plain = codexbar::core::ProviderFetchResult::new(
        codexbar::core::UsageSnapshot::new(RateWindow::new(0.0)),
        "web",
    )
    .with_cost(codexbar::core::CostSnapshot::new(1.0, "USD", "This month"));
    let json = serde_json::to_value(ProviderUsageSnapshot::from_fetch_result(
        ProviderId::LithosAI,
        &metadata,
        &plain,
        None,
        None,
    ))
    .unwrap();
    assert!(json["cost"].get("titleKey").is_none());
}

#[test]
fn card_cost_drops_a_balance_the_provider_keeps_off_the_card() {
    let cost = codexbar::core::CostSnapshot::new(25.0, "USD", "API credits")
        .with_limit(100.0)
        .with_balance(75.0);
    assert_eq!(cost_snapshot_bridge(&cost).balance, Some(75.0));

    let card = cost_snapshot_bridge(&cost.balance_off_card());
    assert_eq!(card.balance, None);
    assert_eq!(card.formatted_balance, None);
    assert_eq!(card.balance_updated_at, None);
    assert_eq!((card.limit, card.remaining), (Some(100.0), Some(75.0)));
}

#[test]
fn plan_observation_is_carried_from_fetch_result_for_the_hook() {
    let metadata = codexbar::providers::instantiate_provider(ProviderId::Codex)
        .metadata()
        .clone();
    let observation = codexbar::core::ProviderPlanObservation::new(
        Some("pro"),
        codexbar::core::PlanSource::UsageResponse,
        chrono::Utc::now(),
    );
    let mut usage =
        codexbar::core::UsageSnapshot::new(RateWindow::new(12.0)).with_login_method("ChatGPT Pro");
    usage.plan_observation = observation.clone();
    let result = codexbar::core::ProviderFetchResult::new(usage, "oauth");
    let snapshot =
        ProviderUsageSnapshot::from_fetch_result(ProviderId::Codex, &metadata, &result, None, None);
    assert!(observation.is_some());
    assert_eq!(snapshot.plan_observation, observation);
    assert_eq!(snapshot.plan_name.as_deref(), Some("ChatGPT Pro"));

    // A display label alone is never promoted to hook provenance.
    let label_only =
        codexbar::core::UsageSnapshot::new(RateWindow::new(12.0)).with_login_method("ChatGPT Pro");
    let result = codexbar::core::ProviderFetchResult::new(label_only, "oauth");
    let snapshot =
        ProviderUsageSnapshot::from_fetch_result(ProviderId::Codex, &metadata, &result, None, None);
    assert!(snapshot.plan_observation.is_none());
}

/// U87-006: Nous Portal leaves its day and week lane labels to the provider
/// spec (`nous::tests` asserts the snapshot carries none), so the bridge must
/// name them Daily and Weekly and carry the provider's Monthly key for the month lane.
#[test]
fn nous_lanes_take_daily_weekly_and_monthly_labels_at_the_bridge() {
    let now = chrono::Utc::now();
    let window = |used: f64, minutes: u32, days: i64| {
        RateWindow::with_details(
            used,
            Some(minutes),
            Some(now + chrono::Duration::days(days)),
            None,
        )
    };
    let usage = codexbar::core::UsageSnapshot::new(window(10.0, 1_440, 1))
        .with_secondary(window(30.0, 10_080, 4))
        .with_tertiary(window(50.0, 43_200, 20));
    let metadata = codexbar::providers::instantiate_provider(ProviderId::Nous)
        .metadata()
        .clone();
    let result = ProviderFetchResult::new(usage, "api");
    let bridged = serde_json::to_value(ProviderUsageSnapshot::from_fetch_result(
        ProviderId::Nous,
        &metadata,
        &result,
        None,
        None,
    ))
    .unwrap();

    assert_eq!(bridged["primaryLabel"], "Daily");
    assert_eq!(bridged["secondaryLabel"], "Weekly");
    assert_eq!(bridged["tertiaryLabel"], "monthly");
    // Upstream names the Nous month lane "Monthly", not the generic cadence.
    assert_eq!(bridged["tertiaryLabelKey"], "ProviderLabelMonthly");
}
