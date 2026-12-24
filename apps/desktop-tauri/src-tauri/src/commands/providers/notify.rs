use super::*;

pub(super) fn update_tray_and_notifications(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, Mutex<AppState>>,
    settings: &Settings,
    token_accounts: &HashMap<ProviderId, ProviderAccountData>,
    credential_epochs: &HashMap<ProviderId, u64>,
) -> Result<(), String> {
    crate::tray_bridge::refresh_tray_presentation(app);
    notify_usage_thresholds(state, settings, token_accounts, credential_epochs)
}

/// Synthetic proof seeds stay in the tray but must never fire toasts or
/// quota hooks when a refresh of other providers publishes.
fn without_seeded_providers(
    cached: &[ProviderUsageSnapshot],
    seeded: &std::collections::HashSet<ProviderId>,
) -> Vec<ProviderUsageSnapshot> {
    cached
        .iter()
        .filter(|snapshot| {
            ProviderId::from_cli_name(&snapshot.provider_id).is_none_or(|id| !seeded.contains(&id))
        })
        .cloned()
        .collect()
}

fn selected_account<'a>(
    settings: &Settings,
    token_accounts: &'a HashMap<ProviderId, ProviderAccountData>,
    provider: ProviderId,
) -> Option<&'a codexbar::core::TokenAccount> {
    settings.selected_token_account(provider, token_accounts.get(&provider))
}

fn notify_usage_thresholds(
    state: &tauri::State<'_, Mutex<AppState>>,
    settings: &Settings,
    token_accounts: &HashMap<ProviderId, ProviderAccountData>,
    credential_epochs: &HashMap<ProviderId, u64>,
) -> Result<(), String> {
    let cli_map = codexbar::core::cli_name_map();
    let persistence = {
        let mut guard = state.lock().map_err(|e| e.to_string())?;
        let cached = without_seeded_providers(&guard.provider_cache, &guard.seeded_provider_ids);
        for snapshot in &cached {
            // `token_accounts` belongs to this batch, so a provider whose
            // credentials changed since then waits for its own refresh.
            if snapshot.error.is_none()
                && let Some(&provider) = cli_map.get(snapshot.provider_id.as_str())
                && crate::commands::credentials_are_current(
                    &guard,
                    provider,
                    credential_epochs.get(&provider).copied().unwrap_or(0),
                )
            {
                let token_account_id =
                    selected_account(settings, token_accounts, provider).map(|account| account.id);
                let warning_identity = WarningIdentity::new(
                    provider,
                    &snapshot.source_label,
                    snapshot.account_email.as_deref(),
                    snapshot.account_organization.as_deref(),
                    token_account_id,
                );
                // Hooks keep their own per-source baselines (edge-triggered, first sample
                // never fires), so they stay on the source key; only toast dedupe below
                // bridges account-identity gaps.
                let account = warning_identity.threshold_key();
                let scope = warning_identity.gap_scope();
                // Skip all session consumers for synthetic/no-session
                // placeholders (e.g. Claude OAuth five_hour: null).
                let session_account = resolve_toast_account(
                    &mut guard.notification_manager,
                    provider,
                    &scope,
                    "session",
                    &snapshot.primary,
                    settings,
                );
                if guard.notification_manager.check_session_lane(
                    provider,
                    &session_account,
                    snapshot.primary.used_percent,
                    snapshot.primary.is_informational,
                    settings,
                ) {
                    dispatch_quota_hooks(
                        settings,
                        provider,
                        &account,
                        "session",
                        snapshot.primary.used_percent,
                    );
                }
                if let Some(weekly) = &snapshot.secondary
                    && !weekly.is_informational
                {
                    let weekly_account = resolve_toast_account(
                        &mut guard.notification_manager,
                        provider,
                        &scope,
                        "weekly",
                        weekly,
                        settings,
                    );
                    guard.notification_manager.check_and_notify(
                        provider,
                        &weekly_account,
                        "weekly",
                        weekly.used_percent,
                        settings,
                    );
                    dispatch_quota_hooks(
                        settings,
                        provider,
                        &account,
                        "weekly",
                        weekly.used_percent,
                    );
                }
                let token_account_label = selected_account(settings, token_accounts, provider)
                    .map(|account| account.label.as_str());
                guard.notification_manager.observe_limit_reset(
                    limit_reset_sample(
                        provider,
                        snapshot,
                        &warning_identity,
                        token_account_label,
                        &session_account,
                        settings,
                    ),
                    settings,
                );
                notify_predictive_pace(
                    &mut guard.notification_manager,
                    provider,
                    snapshot,
                    token_accounts,
                    settings,
                );
            }
        }
        guard
            .notification_manager
            .finish_limit_reset_batch(settings, chrono::Utc::now())
    };
    if let Some(persistence) = persistence {
        persistence.apply();
    }
    Ok(())
}

/// Reset-detector input for one cached snapshot. Only real session lanes
/// (1..=360 minutes) and the 7-day weekly lane are observed.
pub(in crate::commands) fn limit_reset_sample<'a>(
    provider: ProviderId,
    snapshot: &ProviderUsageSnapshot,
    identity: &WarningIdentity,
    token_account_label: Option<&str>,
    session_transition_account: &'a str,
    settings: &Settings,
) -> LimitResetSample<'a> {
    let label = token_account_label
        .filter(|label| !label.trim().is_empty())
        .or(snapshot.account_email.as_deref())
        .filter(|label| !label.trim().is_empty())
        .or(snapshot.account_organization.as_deref());
    let account = identity.limit_reset_account(label, settings.hide_personal_info);
    let observed_at = chrono::DateTime::parse_from_rfc3339(&snapshot.updated_at)
        .ok()
        .map(|date| date.with_timezone(&chrono::Utc));
    let observe = |lane: &RateWindowSnapshot| {
        Some(LimitResetObservation {
            used_percent: lane.used_percent,
            observed_at: observed_at?,
            reset_boundary: lane
                .resets_at
                .as_deref()
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .map(|date| date.with_timezone(&chrono::Utc)),
        })
    };
    let session = Some(&snapshot.primary)
        .filter(|lane| {
            !lane.is_informational && lane.window_minutes.is_some_and(|m| (1..=360).contains(&m))
        })
        .and_then(observe);
    // The weekly lane is picked by window length, not slot: providers like
    // Grok publish their weekly billing window as the primary.
    let weekly = snapshot
        .secondary
        .as_ref()
        .filter(|lane| !lane.is_informational && lane.window_minutes == Some(10080))
        .or_else(|| {
            Some(&snapshot.primary)
                .filter(|lane| !lane.is_informational && lane.window_minutes == Some(10080))
        })
        .and_then(observe);
    LimitResetSample {
        provider,
        account,
        session_transition_account,
        session,
        weekly,
    }
}

/// Account key a toast lane is deduped under (see `NotificationManager::resolve_warning_account`).
/// Informational placeholders are not observed, matching `check_session_lane`.
fn resolve_toast_account(
    manager: &mut codexbar::notifications::NotificationManager,
    provider: ProviderId,
    scope: &WarningScope,
    window: &str,
    lane: &RateWindowSnapshot,
    settings: &Settings,
) -> String {
    if lane.is_informational {
        return scope.key().to_string();
    }
    let resets_at = lane.resets_at_utc();
    manager.resolve_warning_account(
        provider,
        scope,
        window,
        lane.used_percent,
        resets_at,
        settings,
    )
}

fn dispatch_quota_hooks(
    settings: &Settings,
    provider: ProviderId,
    account: &str,
    window: &str,
    used_percent: f64,
) {
    if !settings.hooks_enabled {
        return;
    }
    let thresholds = settings.usage_thresholds(provider, window);
    let account = if settings.hide_personal_info || account.is_empty() {
        None
    } else {
        Some(account)
    };
    codexbar::core::emit_quota_threshold_hooks(
        true,
        provider.cli_name(),
        window,
        used_percent,
        thresholds.high,
        thresholds.critical,
        account,
    );
}

/// Stable account discriminator for threshold/session toast dedupe.
/// Prefer token-account id, then email, org, plan; empty for single-account lanes.
pub(in crate::commands) fn quota_notification_account_identity(
    snapshot: &ProviderUsageSnapshot,
    token_account_id: Option<uuid::Uuid>,
) -> String {
    ProviderId::from_cli_name(&snapshot.provider_id)
        .map(|provider| {
            WarningIdentity::new(
                provider,
                &snapshot.source_label,
                snapshot.account_email.as_deref(),
                snapshot.account_organization.as_deref(),
                token_account_id,
            )
            .threshold_key()
        })
        .unwrap_or_default()
}

fn notify_predictive_pace(
    manager: &mut codexbar::notifications::NotificationManager,
    provider: ProviderId,
    snapshot: &ProviderUsageSnapshot,
    token_accounts: &HashMap<ProviderId, ProviderAccountData>,
    settings: &Settings,
) {
    let enabled = settings.show_notifications && settings.predictive_pace_warning_enabled;
    manager.set_predictive_warnings_enabled(provider, enabled);
    if !enabled || !matches!(provider, ProviderId::Claude | ProviderId::Codex) {
        return;
    }

    let token_account_id =
        selected_account(settings, token_accounts, provider).map(|account| account.id);
    let warning_identity = WarningIdentity::new(
        provider,
        &snapshot.source_label,
        snapshot.account_email.as_deref(),
        None,
        token_account_id,
    );
    let Some(identity) = warning_identity.predictive_key() else {
        return;
    };
    let observed_at = parse_utc(&snapshot.updated_at);

    for (warning_window, window, default_window_minutes) in [
        (
            codexbar::notifications::PredictiveWarningWindow::Session,
            Some(&snapshot.primary),
            300,
        ),
        (
            codexbar::notifications::PredictiveWarningWindow::Weekly,
            snapshot.secondary.as_ref(),
            10080,
        ),
    ] {
        let Some(window) = window else {
            continue;
        };
        if window.is_informational {
            continue;
        }
        let rate_window = window.to_rate_window();
        let Some(pace) = codexbar::core::UsagePace::weekly(
            &rate_window,
            observed_at,
            default_window_minutes,
            settings.weekly_progress_work_days,
        ) else {
            continue;
        };
        manager.check_predictive_pace(
            provider,
            &identity,
            warning_window,
            &rate_window,
            &pace,
            settings,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(provider_id: &str) -> ProviderUsageSnapshot {
        crate::proof_harness::parse_seed_usage_snapshots(
            &serde_json::json!([{ "providerId": provider_id, "primary": { "usedPercent": 95.0 } }])
                .to_string(),
            Some(&crate::proof_harness::ProofConfig {
                target_surface: "trayPanel".into(),
                settings_tab: None,
                target_payload: None,
            }),
        )
        .unwrap()
        .remove(0)
    }

    /// A Grok `UsageSnapshot` shaped like `result_from_billing`: the billing
    /// window is the primary lane and `secondary` stays empty.
    fn grok_snapshot(window_minutes: u32) -> ProviderUsageSnapshot {
        let metadata = instantiate_provider(ProviderId::Grok).metadata().clone();
        let primary = codexbar::core::RateWindow::with_details(
            42.0,
            Some(window_minutes),
            Some(chrono::Utc::now() + chrono::Duration::days(3)),
            None,
        );
        let result =
            ProviderFetchResult::new(codexbar::core::UsageSnapshot::new(primary), "grok-cli");
        ProviderUsageSnapshot::from_fetch_result(ProviderId::Grok, &metadata, &result, None, None)
    }

    fn grok_limit_reset_sample(snapshot: &ProviderUsageSnapshot) -> LimitResetSample<'static> {
        let identity = WarningIdentity::new(
            ProviderId::Grok,
            &snapshot.source_label,
            snapshot.account_email.as_deref(),
            snapshot.account_organization.as_deref(),
            None,
        );
        limit_reset_sample(
            ProviderId::Grok,
            snapshot,
            &identity,
            None,
            "",
            &Settings::default(),
        )
    }

    // The billing shape this feeds is pinned by Grok's `weekly_billing_cycle_shape_for_reset_detection` test.
    #[test]
    fn weekly_window_length_not_slot_drives_reset_detection() {
        let sample = grok_limit_reset_sample(&grok_snapshot(10_080));
        assert!(sample.session.is_none());
        let weekly = sample.weekly.expect("weekly primary observed");
        assert_eq!(weekly.used_percent, 42.0);

        let sample = grok_limit_reset_sample(&grok_snapshot(300));
        assert!(sample.session.is_some());
        assert!(sample.weekly.is_none());
    }

    #[test]
    fn automatic_leaves_a_saved_cookie_account_out_of_warnings() {
        let mut data = ProviderAccountData::new();
        data.add_account(codexbar::core::TokenAccount::new(
            "Work",
            "sessionKey=fixture",
        ));
        let accounts = HashMap::from([(ProviderId::Claude, data)]);
        let mut settings = Settings::default();
        assert_eq!(
            selected_account(&settings, &accounts, ProviderId::Claude).map(|a| a.label.as_str()),
            Some("Work")
        );
        settings.set_cookie_source(ProviderId::Claude, "auto");
        assert!(
            selected_account(&settings, &accounts, ProviderId::Claude).is_none(),
            "an explicit Automatic source leaves the saved cookie account inactive"
        );
        settings.set_cookie_source(ProviderId::Claude, "manual");
        assert_eq!(
            selected_account(&settings, &accounts, ProviderId::Claude).map(|a| a.label.as_str()),
            Some("Work")
        );
    }

    #[test]
    fn seeded_providers_are_left_out_of_notification_input() {
        let cached = vec![snapshot("codex"), snapshot("claude")];
        let seeded = std::collections::HashSet::from([ProviderId::Codex]);
        let ids = |snapshots: Vec<ProviderUsageSnapshot>| {
            snapshots
                .into_iter()
                .map(|s| s.provider_id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(without_seeded_providers(&cached, &seeded)), ["claude"]);
        assert_eq!(
            ids(without_seeded_providers(
                &cached,
                &std::collections::HashSet::new()
            )),
            ["codex", "claude"]
        );
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    /// Window lengths the reset detector distinguishes: the 7-day weekly lane
    /// (10080), session lanes and their boundaries, near-weekly neighbours and
    /// unrelated lengths.
    fn window_minutes_strategy() -> impl Strategy<Value = Option<u32>> {
        prop_oneof![
            Just(Some(10_080)),
            Just(Some(300)),
            Just(Some(60)),
            Just(Some(1)),
            Just(Some(360)),
            Just(Some(361)),
            Just(Some(10_079)),
            Just(Some(10_081)),
            (0u32..=525_600u32).prop_map(Some),
            Just(None),
        ]
    }

    /// `(used_percent, window_minutes, is_informational, resets_at)` for one
    /// rate window lane.
    fn lane_strategy() -> impl Strategy<Value = (f64, Option<u32>, bool, Option<String>)> {
        (
            (0u16..=10_000u16).prop_map(|value| f64::from(value) / 100.0),
            window_minutes_strategy(),
            any::<bool>(),
            prop_oneof![
                4 => proptest::option::of((0i64..86_400i64).prop_map(|secs| {
                    chrono::DateTime::from_timestamp(secs, 0)
                        .expect("in-range timestamp")
                        .to_rfc3339()
                })),
                1 => Just(Some("not-a-date".to_string())),
                1 => Just(None),
            ],
        )
    }

    fn rate_window(
        (used_percent, window_minutes, is_informational, resets_at): (
            f64,
            Option<u32>,
            bool,
            Option<String>,
        ),
    ) -> RateWindowSnapshot {
        RateWindowSnapshot {
            used_percent,
            window_minutes,
            is_informational,
            resets_at,
            ..Default::default()
        }
    }

    proptest! {
        /// B034 (0.85.0): the weekly reset lane is picked by window length
        /// (10080 minutes), secondary slot first then primary, so a provider
        /// whose weekly window is the primary still yields a weekly sample;
        /// the session lane only reads the primary's 1..=360-minute window.
        #[test]
        fn weekly_reset_lane_is_chosen_by_window_length_not_slot(
            primary in lane_strategy(),
            secondary in proptest::option::of(lane_strategy()),
            observed_secs in 0i64..86_400i64,
        ) {
            let primary_lane = rate_window(primary);
            let secondary_lane = secondary.map(rate_window);

            let is_weekly = |lane: &RateWindowSnapshot| {
                !lane.is_informational && lane.window_minutes == Some(10_080)
            };
            let expected_weekly = secondary_lane
                .as_ref()
                .filter(|lane| is_weekly(lane))
                .or_else(|| Some(&primary_lane).filter(|lane| is_weekly(lane)))
                .map(|lane| lane.used_percent);
            let is_session = |lane: &RateWindowSnapshot| {
                !lane.is_informational
                    && lane
                        .window_minutes
                        .is_some_and(|minutes| (1..=360).contains(&minutes))
            };
            let expected_session =
                is_session(&primary_lane).then_some(primary_lane.used_percent);

            let updated_at = chrono::DateTime::from_timestamp(observed_secs, 0)
                .expect("in-range timestamp")
                .to_rfc3339();
            let snapshot = ProviderUsageSnapshot {
                provider_id: "grok".to_string(),
                source_label: "grok-cli".to_string(),
                updated_at,
                primary: primary_lane,
                secondary: secondary_lane,
                ..Default::default()
            };

            let identity = WarningIdentity::new(
                ProviderId::Grok,
                &snapshot.source_label,
                snapshot.account_email.as_deref(),
                snapshot.account_organization.as_deref(),
                None,
            );
            let sample = limit_reset_sample(
                ProviderId::Grok,
                &snapshot,
                &identity,
                None,
                "",
                &Settings::default(),
            );

            prop_assert_eq!(
                sample.weekly.as_ref().map(|obs| obs.used_percent),
                expected_weekly,
                "primary={:?} secondary={:?}",
                snapshot.primary,
                snapshot.secondary,
            );
            prop_assert_eq!(
                sample.session.as_ref().map(|obs| obs.used_percent),
                expected_session,
                "primary={:?}",
                snapshot.primary,
            );
        }
    }
}
