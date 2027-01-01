use super::*;
use serde::Deserializer;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use std::fmt;

fn canonical_provider_id(raw: &str) -> Option<String> {
    ProviderId::from_cli_name(raw).map(|provider| provider.cli_name().to_string())
}

/// A language this build does not know (saved by a newer build) loads as the
/// default instead of failing the whole settings file.
fn deserialize_language_or_default<'de, D>(deserializer: D) -> Result<Language, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value::<Language>(value).unwrap_or_default())
}

fn canonicalize_provider_id_list(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter_map(|raw| canonical_provider_id(&raw))
        .filter(|canonical| seen.insert(canonical.clone()))
        .collect()
}

/// Legacy files have no `menu_bar_icon_style`; they keep what
/// `menu_bar_shows_percent` drew. A present but unknown value falls back the same way.
fn resolve_menu_bar_icon_style(
    stored: Option<&str>,
    legacy_shows_percent: bool,
) -> MenuBarIconStyle {
    stored
        .and_then(MenuBarIconStyle::parse)
        .unwrap_or(if legacy_shows_percent {
            MenuBarIconStyle::Percent
        } else {
            MenuBarIconStyle::Bars
        })
}

/// Canonical ids, deduplicated, capped at [`MERGED_OVERVIEW_PROVIDER_LIMIT`].
pub(crate) fn normalize_merged_overview_selection(ids: Vec<String>) -> Vec<String> {
    let mut ids = canonicalize_provider_id_list(ids);
    ids.truncate(MERGED_OVERVIEW_PROVIDER_LIMIT);
    ids
}

/// Raw `provider_metrics` values, keeping every string so one unknown metric
/// (a newer build's key, a hand-edited `extra:`) never fails the whole file.
/// Non-string values are skipped here; unknown strings are dropped with a
/// warning in [`canonicalize_provider_metrics`].
fn deserialize_metric_keys<'de, D>(deserializer: D) -> Result<HashMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum MetricValue {
        Key(String),
        Other(IgnoredAny),
    }

    let raw = Option::<HashMap<String, MetricValue>>::deserialize(deserializer)?;
    Ok(raw
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(provider, value)| match value {
            MetricValue::Key(key) => Some((provider, key)),
            MetricValue::Other(_) => {
                tracing::warn!(provider = %provider, "ignoring non-string menu bar metric");
                None
            }
        })
        .collect())
}

fn canonicalize_provider_metrics(
    metrics: HashMap<String, String>,
) -> HashMap<String, MetricPreference> {
    let mut entries = metrics
        .into_iter()
        .filter_map(|(raw, key)| {
            let Some(preference) = MetricPreference::from_key(&key) else {
                tracing::warn!(provider = %raw, metric = %key, "ignoring unknown menu bar metric");
                return None;
            };
            let canonical = canonical_provider_id(&raw)?;
            let canonical_spelling = raw.eq_ignore_ascii_case(&canonical);
            Some((canonical, canonical_spelling, raw, preference))
        })
        .collect::<Vec<_>>();

    // HashMap iteration order is unstable. Sort before resolving aliases so a
    // canonical spelling always wins and alias-only collisions are repeatable.
    entries.sort_by(|left, right| {
        left.0
            .cmp(&right.0)
            .then_with(|| left.1.cmp(&right.1))
            .then_with(|| {
                left.2
                    .to_ascii_lowercase()
                    .cmp(&right.2.to_ascii_lowercase())
            })
            .then_with(|| left.2.cmp(&right.2))
    });

    let mut canonical = HashMap::with_capacity(entries.len());
    for (provider_id, _, _, preference) in entries {
        canonical.insert(provider_id, preference);
    }
    canonical
}

fn deserialize_provider_configs<'de, D>(
    deserializer: D,
) -> Result<HashMap<ProviderId, ProviderConfig>, D::Error>
where
    D: Deserializer<'de>,
{
    struct ProviderConfigsVisitor;

    impl<'de> Visitor<'de> for ProviderConfigsVisitor {
        type Value = HashMap<ProviderId, ProviderConfig>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map of provider IDs to provider settings")
        }

        fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
        where
            M: MapAccess<'de>,
        {
            let mut configs = HashMap::with_capacity(map.size_hint().unwrap_or(0));
            while let Some(key) = map.next_key::<String>()? {
                if let Some(provider_id) = ProviderId::from_cli_name(&key) {
                    configs.insert(provider_id, map.next_value()?);
                } else {
                    map.next_value::<IgnoredAny>()?;
                }
            }
            Ok(configs)
        }
    }

    deserializer.deserialize_map(ProviderConfigsVisitor)
}

/// Raw on-disk shape of [`Settings`] used purely for deserialization.
///
/// It mirrors the canonical `Settings` fields but ALSO accepts the legacy
/// flat per-provider fields (`codex_cookie_source`, `alibaba_api_region`,
/// `claude_avoid_keychain_prompts`, …) so existing `settings.json` files keep
/// loading. The `From<RawSettings> for Settings` impl folds any present
/// legacy field into the unified [`provider_configs`](Settings::provider_configs)
/// map.
///
/// Saves go through `Settings`'s derived `Serialize`, which writes only the
/// new format (no legacy flat fields).
#[derive(Debug, Deserialize)]
#[serde(default)]
pub(super) struct RawSettings {
    #[serde(default = "default_preferred_currency_code")]
    preferred_currency_code: String,
    enabled_providers: HashSet<String>,
    refresh_interval_secs: u64,
    #[serde(default)]
    adaptive_refresh: bool,
    refresh_all_providers_on_menu_open: bool,
    #[serde(default = "default_true")]
    status_checks_enabled: bool,
    #[serde(default)]
    low_power_mode: bool,
    #[serde(default)]
    low_power_mode_preference: Option<LowPowerModePreference>,

    start_minimized: bool,
    start_at_login: bool,
    show_notifications: bool,
    sound_enabled: bool,
    notification_sound_paths: NotificationSoundPaths,
    notification_sound_theme: NotificationSoundTheme,
    high_usage_threshold: f64,
    critical_usage_threshold: f64,
    provider_usage_thresholds: HashMap<String, UsageThresholdOverride>,
    merge_tray_icons: bool,
    tray_icon_mode: TrayIconMode,
    stacked_tray_top_provider: Option<String>,
    stacked_tray_bottom_provider: Option<String>,
    #[serde(default = "default_true")]
    switcher_shows_icons: bool,
    menu_bar_shows_highest_usage: bool,
    menu_bar_shows_percent: bool,
    /// `None` when the file predates the key; it then follows `menu_bar_shows_percent`.
    /// Kept as a string so an unknown value never fails the whole file.
    #[serde(default)]
    menu_bar_icon_style: Option<String>,
    #[serde(default)]
    merged_overview_selected_providers: Vec<String>,
    #[serde(default)]
    merged_overview_all_accounts: bool,
    #[serde(default = "default_true")]
    quota_warning_markers_visible: bool,
    #[serde(default = "default_true")]
    highlight_menu_cards_on_hover: bool,
    #[serde(default)]
    workday_tick_style: Option<String>,
    #[serde(default)]
    menu_bar_color_pace: bool,
    #[serde(default)]
    menu_bar_color_by_provider: bool,
    #[serde(default)]
    menu_bar_pace_reserve_positive: bool,
    #[serde(default)]
    providers_sorted_alphabetically: bool,
    #[serde(default)]
    providers_enabled_only: bool,
    show_as_used: bool,
    enable_animations: bool,
    reset_time_relative: bool,
    reset_time_show_both: bool,
    show_reset_when_exhausted: bool,
    predictive_pace_warning_enabled: bool,
    #[serde(default)]
    predictive_pace_warning_lead_hours: u16,
    limit_reset_notifications_enabled: bool,
    codex_reset_credit_expiry_notifications_enabled: bool,
    upcoming_reset_notifications_enabled: bool,
    credential_expiry_notifications_enabled: bool,
    /// `None` when the file predates the key; it then inherits `show_notifications`.
    #[serde(default)]
    session_quota_notifications_enabled: Option<bool>,
    #[serde(default = "default_true")]
    show_pace: bool,
    menu_bar_display_mode: String,
    #[serde(default = "default_overview_layout")]
    overview_layout: String,
    show_all_token_accounts_in_menu: bool,

    // ── New unified per-provider map ─────────────────────────────────
    #[serde(default, deserialize_with = "deserialize_provider_configs")]
    provider_configs: HashMap<ProviderId, ProviderConfig>,

    // ── Legacy flat per-provider fields (migrated on load) ───────────
    #[serde(default)]
    claude_usage_source: Option<String>,
    #[serde(default)]
    codex_usage_source: Option<String>,
    #[serde(default)]
    codex_cookie_source: Option<String>,
    #[serde(default)]
    codex_historical_tracking: Option<bool>,
    #[serde(default)]
    codex_openai_web_extras: Option<bool>,
    #[serde(default)]
    claude_cookie_source: Option<String>,
    #[serde(default)]
    cursor_cookie_source: Option<String>,
    #[serde(default)]
    opencode_cookie_source: Option<String>,
    #[serde(default)]
    opencode_workspace_id: Option<String>,
    #[serde(default)]
    factory_cookie_source: Option<String>,
    #[serde(default)]
    alibaba_cookie_source: Option<String>,
    #[serde(default)]
    alibaba_cookie_header: Option<String>,
    #[serde(default)]
    alibaba_api_region: Option<String>,
    #[serde(default)]
    kimi_cookie_source: Option<String>,
    #[serde(default)]
    kimi_manual_cookie_header: Option<String>,
    #[serde(default)]
    minimax_cookie_source: Option<String>,
    #[serde(default)]
    augment_cookie_source: Option<String>,
    #[serde(default)]
    augment_cookie_header: Option<String>,
    #[serde(default)]
    amp_cookie_source: Option<String>,
    #[serde(default)]
    amp_cookie_header: Option<String>,
    #[serde(default)]
    ollama_cookie_source: Option<String>,
    #[serde(default)]
    ollama_cookie_header: Option<String>,
    #[serde(default)]
    zai_api_region: Option<String>,
    #[serde(default)]
    jetbrains_ide_base_path: Option<String>,
    #[serde(default)]
    minimax_cookie_header: Option<String>,
    #[serde(default)]
    minimax_api_token: Option<String>,
    #[serde(default)]
    minimax_api_region: Option<String>,
    #[serde(default)]
    claude_avoid_keychain_prompts: Option<bool>,

    disable_keychain_access: bool,
    hide_personal_info: bool,
    update_channel: UpdateChannel,
    #[serde(deserialize_with = "deserialize_metric_keys")]
    provider_metrics: HashMap<String, String>,
    provider_order: Vec<String>,
    #[serde(default = "default_global_shortcut")]
    global_shortcut: String,
    switcher_shortcuts: BTreeMap<String, String>,
    codex_custom_sessions_dirs: Vec<String>,
    #[serde(default)]
    antigravity_additional_profile_homes: Vec<String>,
    agent_sessions_enabled: bool,
    #[serde(default)]
    agent_sessions_local_only: bool,
    #[serde(default)]
    stay_awake_enabled: bool,
    agent_session_ssh_hosts: Vec<String>,
    #[serde(default)]
    hooks_enabled: bool,
    #[serde(default)]
    http_proxy_enabled: bool,
    #[serde(default)]
    http_proxy_url: String,
    #[serde(default)]
    http_proxy_username: String,
    #[serde(default)]
    http_proxy_password: String,
    auto_download_updates: bool,
    install_updates_on_quit: bool,
    #[serde(default, deserialize_with = "deserialize_language_or_default")]
    ui_language: Language,
    /// Field-level default: a file without the key predates "System" and
    /// keeps its chosen language (new installs get true from `Settings::default`).
    #[serde(default)]
    ui_language_follows_system: bool,
    theme: ThemePreference,
    #[serde(default = "default_window_scale_percent")]
    window_scale_percent: u16,
    #[serde(default = "default_tray_scale_percent")]
    tray_scale_percent: u16,
    #[serde(default = "default_tray_panel_style")]
    tray_panel_style: String,
    #[serde(default = "default_tray_panel_width")]
    tray_panel_width: u16,
    #[serde(default)]
    tray_panel_always_on_top: bool,
    #[serde(default)]
    tray_panel_movable: bool,
    #[serde(default)]
    tray_panel_keep_height: bool,
    #[serde(default)]
    powertoys_status_pipe_enabled: bool,
    #[serde(default)]
    share_usage_with_cli: bool,
    #[serde(default)]
    error_reporting_enabled: bool,
    #[serde(default)]
    error_reporting_prompted: bool,

    #[serde(default)]
    float_bar_enabled: bool,
    #[serde(default = "default_float_bar_opacity")]
    float_bar_opacity: u8,
    #[serde(default = "default_float_bar_scale")]
    float_bar_scale: u8,
    #[serde(default = "default_float_bar_orientation")]
    float_bar_orientation: String,
    #[serde(default = "default_float_bar_style")]
    float_bar_style: String,
    #[serde(default)]
    float_bar_click_through: bool,
    #[serde(default)]
    float_bar_provider_ids: Vec<String>,
    #[serde(default)]
    float_bar_dark_text: bool,
    #[serde(default)]
    float_bar_show_reset_inline: bool,
    #[serde(default)]
    float_bar_show_cost: bool,
    #[serde(default = "default_spend_activity_view_mode")]
    spend_activity_view_mode: String,
    #[serde(default)]
    float_bar_show_weekly: bool,
    #[serde(default)]
    float_bar_use_provider_order: bool,
    #[serde(default = "default_true")]
    promote_tray_icon: bool,
    #[serde(default = "default_true")]
    claude_daily_routines_usage_visible: bool,
    #[serde(default)]
    claude_allow_reading_claude_code_credentials: bool,
    #[serde(default)]
    weekly_progress_work_days: Option<u8>,
    #[serde(default = "default_alibaba_token_plan_region")]
    alibaba_token_plan_region: String,
    #[serde(default)]
    codex_external_oauth_sources_allowed: bool,
    #[serde(default)]
    cost_summary_display_style: CostSummaryDisplayStyle,
    #[serde(default)]
    open_codex_usage_logs_enabled: bool,
    #[serde(default)]
    hide_native_codex_cost_when_open_codex_present: bool,
    #[serde(default)]
    cost_reporting_period: CostReportingPeriod,
    #[serde(default)]
    cost_usage_bucket_time_zone: String,
    #[serde(default = "default_true")]
    cost_usage_enabled: bool,
    /// `None` when the key is missing, so the value copies `cost_reporting_period`.
    #[serde(default)]
    spend_dashboard_period: Option<CostReportingPeriod>,
    #[serde(default)]
    spend_dashboard_hidden_source_ids: Vec<String>,
}

impl Default for RawSettings {
    fn default() -> Self {
        let s = Settings::default();
        Self {
            preferred_currency_code: s.preferred_currency_code,
            enabled_providers: s.enabled_providers,
            refresh_interval_secs: s.refresh_interval_secs,
            adaptive_refresh: s.adaptive_refresh,
            refresh_all_providers_on_menu_open: s.refresh_all_providers_on_menu_open,
            status_checks_enabled: s.status_checks_enabled,
            low_power_mode: s.low_power_mode_preference == LowPowerModePreference::On,
            low_power_mode_preference: Some(s.low_power_mode_preference),
            start_minimized: s.start_minimized,
            start_at_login: s.start_at_login,
            show_notifications: s.show_notifications,
            sound_enabled: s.sound_enabled,
            notification_sound_paths: s.notification_sound_paths,
            notification_sound_theme: s.notification_sound_theme,
            high_usage_threshold: s.high_usage_threshold,
            critical_usage_threshold: s.critical_usage_threshold,
            provider_usage_thresholds: HashMap::new(),
            merge_tray_icons: s.merge_tray_icons,
            tray_icon_mode: s.tray_icon_mode,
            stacked_tray_top_provider: s.stacked_tray_top_provider,
            stacked_tray_bottom_provider: s.stacked_tray_bottom_provider,
            switcher_shows_icons: s.switcher_shows_icons,
            menu_bar_shows_highest_usage: s.menu_bar_shows_highest_usage,
            menu_bar_shows_percent: s.menu_bar_shows_percent,
            menu_bar_icon_style: Some(s.menu_bar_icon_style.as_str().to_string()),
            merged_overview_selected_providers: s.merged_overview_selected_providers,
            merged_overview_all_accounts: s.merged_overview_all_accounts,
            quota_warning_markers_visible: s.quota_warning_markers_visible,
            highlight_menu_cards_on_hover: s.highlight_menu_cards_on_hover,
            workday_tick_style: Some(s.workday_tick_style.as_str().to_string()),
            menu_bar_color_pace: s.menu_bar_color_pace,
            menu_bar_color_by_provider: s.menu_bar_color_by_provider,
            menu_bar_pace_reserve_positive: s.menu_bar_pace_reserve_positive,
            providers_sorted_alphabetically: s.providers_sorted_alphabetically,
            providers_enabled_only: s.providers_enabled_only,
            show_as_used: s.show_as_used,
            enable_animations: s.enable_animations,
            reset_time_relative: s.reset_time_relative,
            reset_time_show_both: s.reset_time_show_both,
            show_reset_when_exhausted: s.show_reset_when_exhausted,
            predictive_pace_warning_enabled: s.predictive_pace_warning_enabled,
            predictive_pace_warning_lead_hours: s.predictive_pace_warning_lead_hours,
            limit_reset_notifications_enabled: s.limit_reset_notifications_enabled,
            codex_reset_credit_expiry_notifications_enabled: s
                .codex_reset_credit_expiry_notifications_enabled,
            upcoming_reset_notifications_enabled: s.upcoming_reset_notifications_enabled,
            credential_expiry_notifications_enabled: s.credential_expiry_notifications_enabled,
            session_quota_notifications_enabled: Some(s.session_quota_notifications_enabled),
            show_pace: s.show_pace,
            menu_bar_display_mode: s.menu_bar_display_mode,
            overview_layout: s.overview_layout,
            show_all_token_accounts_in_menu: s.show_all_token_accounts_in_menu,
            provider_configs: s.provider_configs,
            claude_usage_source: None,
            codex_usage_source: None,
            codex_cookie_source: None,
            codex_historical_tracking: None,
            codex_openai_web_extras: None,
            claude_cookie_source: None,
            cursor_cookie_source: None,
            opencode_cookie_source: None,
            opencode_workspace_id: None,
            factory_cookie_source: None,
            alibaba_cookie_source: None,
            alibaba_cookie_header: None,
            alibaba_api_region: None,
            kimi_cookie_source: None,
            kimi_manual_cookie_header: None,
            minimax_cookie_source: None,
            augment_cookie_source: None,
            augment_cookie_header: None,
            amp_cookie_source: None,
            amp_cookie_header: None,
            ollama_cookie_source: None,
            ollama_cookie_header: None,
            zai_api_region: None,
            jetbrains_ide_base_path: None,
            minimax_cookie_header: None,
            minimax_api_token: None,
            minimax_api_region: None,
            claude_avoid_keychain_prompts: None,
            disable_keychain_access: s.disable_keychain_access,
            hide_personal_info: s.hide_personal_info,
            update_channel: s.update_channel,
            provider_metrics: s
                .provider_metrics
                .into_iter()
                .map(|(provider, metric)| (provider, metric.key().into_owned()))
                .collect(),
            provider_order: s.provider_order,
            global_shortcut: s.global_shortcut,
            switcher_shortcuts: s.switcher_shortcuts,
            codex_custom_sessions_dirs: s.codex_custom_sessions_dirs,
            antigravity_additional_profile_homes: s.antigravity_additional_profile_homes,
            agent_sessions_enabled: s.agent_sessions_enabled,
            agent_sessions_local_only: s.agent_sessions_local_only,
            stay_awake_enabled: s.stay_awake_enabled,
            agent_session_ssh_hosts: s.agent_session_ssh_hosts,
            hooks_enabled: s.hooks_enabled,
            http_proxy_enabled: s.http_proxy_enabled,
            http_proxy_url: s.http_proxy_url,
            http_proxy_username: s.http_proxy_username,
            http_proxy_password: s.http_proxy_password,
            auto_download_updates: s.auto_download_updates,
            install_updates_on_quit: s.install_updates_on_quit,
            ui_language: s.ui_language,
            ui_language_follows_system: s.ui_language_follows_system,
            theme: s.theme,
            window_scale_percent: s.window_scale_percent,
            tray_scale_percent: s.tray_scale_percent,
            tray_panel_style: s.tray_panel_style,
            tray_panel_width: s.tray_panel_width,
            tray_panel_always_on_top: s.tray_panel_always_on_top,
            tray_panel_movable: s.tray_panel_movable,
            tray_panel_keep_height: s.tray_panel_keep_height,
            powertoys_status_pipe_enabled: s.powertoys_status_pipe_enabled,
            share_usage_with_cli: s.share_usage_with_cli,
            error_reporting_enabled: s.error_reporting_enabled,
            error_reporting_prompted: s.error_reporting_prompted,
            float_bar_enabled: s.float_bar_enabled,
            float_bar_opacity: s.float_bar_opacity,
            float_bar_scale: s.float_bar_scale,
            float_bar_orientation: s.float_bar_orientation,
            float_bar_style: s.float_bar_style,
            float_bar_click_through: s.float_bar_click_through,
            float_bar_provider_ids: s.float_bar_provider_ids,
            float_bar_dark_text: s.float_bar_dark_text,
            float_bar_show_reset_inline: s.float_bar_show_reset_inline,
            float_bar_show_cost: s.float_bar_show_cost,
            spend_activity_view_mode: s.spend_activity_view_mode,
            float_bar_show_weekly: s.float_bar_show_weekly,
            float_bar_use_provider_order: s.float_bar_use_provider_order,
            promote_tray_icon: s.promote_tray_icon,
            claude_daily_routines_usage_visible: s.claude_daily_routines_usage_visible,
            claude_allow_reading_claude_code_credentials: s
                .claude_allow_reading_claude_code_credentials,
            weekly_progress_work_days: s.weekly_progress_work_days,
            alibaba_token_plan_region: s.alibaba_token_plan_region,
            codex_external_oauth_sources_allowed: s.codex_external_oauth_sources_allowed,
            cost_summary_display_style: s.cost_summary_display_style,
            open_codex_usage_logs_enabled: s.open_codex_usage_logs_enabled,
            hide_native_codex_cost_when_open_codex_present: s
                .hide_native_codex_cost_when_open_codex_present,
            cost_reporting_period: s.cost_reporting_period,
            cost_usage_bucket_time_zone: s.cost_usage_bucket_time_zone,
            cost_usage_enabled: s.cost_usage_enabled,
            // Missing means "copy cost_reporting_period" (legacy files).
            spend_dashboard_period: None,
            spend_dashboard_hidden_source_ids: s.spend_dashboard_hidden_source_ids,
        }
    }
}

impl From<RawSettings> for Settings {
    fn from(raw: RawSettings) -> Self {
        let mut provider_configs = raw.provider_configs;

        // Helper closures to lazily insert per-provider configs from legacy
        // flat fields. Existing `provider_configs` entries take precedence.
        fn set_cookie_source(
            map: &mut HashMap<ProviderId, ProviderConfig>,
            id: ProviderId,
            value: Option<String>,
        ) {
            if let Some(v) = value {
                let entry = map.entry(id).or_default();
                if entry.cookie_source.is_none() {
                    entry.cookie_source = Some(v);
                }
            }
        }
        fn set_usage_source(
            map: &mut HashMap<ProviderId, ProviderConfig>,
            id: ProviderId,
            value: Option<String>,
        ) {
            if let Some(v) = value {
                let entry = map.entry(id).or_default();
                if entry.usage_source.is_none() {
                    entry.usage_source = Some(v);
                }
            }
        }
        fn set_region(
            map: &mut HashMap<ProviderId, ProviderConfig>,
            id: ProviderId,
            value: Option<String>,
        ) {
            if let Some(v) = value {
                let entry = map.entry(id).or_default();
                if entry.api_region.is_none() {
                    entry.api_region = Some(v);
                }
            }
        }
        fn set_header(
            map: &mut HashMap<ProviderId, ProviderConfig>,
            id: ProviderId,
            value: Option<String>,
        ) {
            if let Some(v) = value {
                let entry = map.entry(id).or_default();
                if entry.manual_cookie_header.is_none() {
                    entry.manual_cookie_header = Some(v);
                }
            }
        }

        set_cookie_source(
            &mut provider_configs,
            ProviderId::Codex,
            raw.codex_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::Claude,
            raw.claude_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::Cursor,
            raw.cursor_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::OpenCode,
            raw.opencode_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::Factory,
            raw.factory_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::Alibaba,
            raw.alibaba_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::Kimi,
            raw.kimi_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::MiniMax,
            raw.minimax_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::Augment,
            raw.augment_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::Amp,
            raw.amp_cookie_source,
        );
        set_cookie_source(
            &mut provider_configs,
            ProviderId::Ollama,
            raw.ollama_cookie_source,
        );

        set_usage_source(
            &mut provider_configs,
            ProviderId::Claude,
            raw.claude_usage_source,
        );
        set_usage_source(
            &mut provider_configs,
            ProviderId::Codex,
            raw.codex_usage_source,
        );

        set_region(
            &mut provider_configs,
            ProviderId::Alibaba,
            raw.alibaba_api_region,
        );
        set_region(&mut provider_configs, ProviderId::Zai, raw.zai_api_region);
        set_region(
            &mut provider_configs,
            ProviderId::MiniMax,
            raw.minimax_api_region,
        );
        set_region(
            &mut provider_configs,
            ProviderId::AlibabaTokenPlan,
            Some(raw.alibaba_token_plan_region.clone()).filter(|v| !v.trim().is_empty()),
        );

        set_header(
            &mut provider_configs,
            ProviderId::Alibaba,
            raw.alibaba_cookie_header,
        );
        set_header(
            &mut provider_configs,
            ProviderId::Kimi,
            raw.kimi_manual_cookie_header,
        );
        set_header(
            &mut provider_configs,
            ProviderId::Augment,
            raw.augment_cookie_header,
        );
        set_header(
            &mut provider_configs,
            ProviderId::Amp,
            raw.amp_cookie_header,
        );
        set_header(
            &mut provider_configs,
            ProviderId::Ollama,
            raw.ollama_cookie_header,
        );
        set_header(
            &mut provider_configs,
            ProviderId::MiniMax,
            raw.minimax_cookie_header,
        );

        if let Some(v) = raw.opencode_workspace_id {
            let entry = provider_configs.entry(ProviderId::OpenCode).or_default();
            if entry.workspace_id.is_none() {
                entry.workspace_id = Some(v);
            }
        }
        if let Some(v) = raw.minimax_api_token {
            let entry = provider_configs.entry(ProviderId::MiniMax).or_default();
            if entry.api_token.is_none() {
                entry.api_token = Some(v);
            }
        }
        if let Some(v) = raw.jetbrains_ide_base_path {
            let entry = provider_configs.entry(ProviderId::JetBrains).or_default();
            if entry.ide_base_path.is_none() {
                entry.ide_base_path = Some(v);
            }
        }
        if let Some(v) = raw.codex_openai_web_extras {
            let entry = provider_configs.entry(ProviderId::Codex).or_default();
            if entry.openai_web_extras.is_none() {
                entry.openai_web_extras = Some(v);
            }
        }
        if let Some(v) = raw.codex_historical_tracking
            && v
        {
            provider_configs
                .entry(ProviderId::Codex)
                .or_default()
                .historical_tracking = true;
        }
        if let Some(v) = raw.claude_avoid_keychain_prompts
            && v
        {
            provider_configs
                .entry(ProviderId::Claude)
                .or_default()
                .avoid_keychain_prompts = true;
        }

        for config in provider_configs.values_mut() {
            config.quota_warnings = config.quota_warnings.normalized();
        }
        // Migration #5: legacy per-provider threshold overrides move into
        // `provider_configs.<id>.quota_warnings`; only the new key is saved.
        let legacy_usage_thresholds_pending = !raw.provider_usage_thresholds.is_empty();
        super::types::migrate_legacy_usage_thresholds(
            &mut provider_configs,
            raw.provider_usage_thresholds,
        );

        let low_power_mode_preference = match raw.low_power_mode_preference {
            // A legacy writer may know only the boolean and leave the new field
            // at its serialized default. Preserve the previously enabled state.
            Some(LowPowerModePreference::Off) if raw.low_power_mode => LowPowerModePreference::On,
            Some(preference) => preference,
            None if raw.low_power_mode => LowPowerModePreference::On,
            None => LowPowerModePreference::Off,
        };

        Settings {
            preferred_currency_code: crate::currency::normalize_preferred_currency(
                &raw.preferred_currency_code,
            ),
            enabled_providers: raw
                .enabled_providers
                .into_iter()
                .filter_map(|provider_id| canonical_provider_id(&provider_id))
                .collect(),
            refresh_interval_secs: raw.refresh_interval_secs,
            adaptive_refresh: raw.adaptive_refresh,
            refresh_all_providers_on_menu_open: raw.refresh_all_providers_on_menu_open,
            status_checks_enabled: raw.status_checks_enabled,
            low_power_mode_preference,
            start_minimized: raw.start_minimized,
            start_at_login: raw.start_at_login,
            show_notifications: raw.show_notifications,
            sound_enabled: raw.sound_enabled,
            notification_sound_paths: raw.notification_sound_paths,
            notification_sound_theme: raw.notification_sound_theme,
            high_usage_threshold: raw.high_usage_threshold,
            critical_usage_threshold: raw.critical_usage_threshold,
            merge_tray_icons: raw.merge_tray_icons,
            tray_icon_mode: raw.tray_icon_mode,
            stacked_tray_top_provider: raw
                .stacked_tray_top_provider
                .and_then(|provider_id| canonical_provider_id(&provider_id)),
            stacked_tray_bottom_provider: raw
                .stacked_tray_bottom_provider
                .and_then(|provider_id| canonical_provider_id(&provider_id)),
            switcher_shows_icons: raw.switcher_shows_icons,
            menu_bar_shows_highest_usage: raw.menu_bar_shows_highest_usage,
            menu_bar_shows_percent: raw.menu_bar_shows_percent,
            menu_bar_icon_style: resolve_menu_bar_icon_style(
                raw.menu_bar_icon_style.as_deref(),
                raw.menu_bar_shows_percent,
            ),
            merged_overview_selected_providers: normalize_merged_overview_selection(
                raw.merged_overview_selected_providers,
            ),
            merged_overview_all_accounts: raw.merged_overview_all_accounts,
            quota_warning_markers_visible: raw.quota_warning_markers_visible,
            highlight_menu_cards_on_hover: raw.highlight_menu_cards_on_hover,
            workday_tick_style: raw
                .workday_tick_style
                .as_deref()
                .and_then(WorkdayTickStyle::parse)
                .unwrap_or_default(),
            menu_bar_color_pace: raw.menu_bar_color_pace,
            menu_bar_color_by_provider: raw.menu_bar_color_by_provider,
            menu_bar_pace_reserve_positive: raw.menu_bar_pace_reserve_positive,
            providers_sorted_alphabetically: raw.providers_sorted_alphabetically,
            providers_enabled_only: raw.providers_enabled_only,
            show_as_used: raw.show_as_used,
            enable_animations: raw.enable_animations,
            reset_time_relative: raw.reset_time_relative,
            reset_time_show_both: raw.reset_time_show_both,
            show_reset_when_exhausted: raw.show_reset_when_exhausted,
            predictive_pace_warning_enabled: raw.predictive_pace_warning_enabled,
            predictive_pace_warning_lead_hours: clamp_predictive_pace_warning_lead_hours(
                raw.predictive_pace_warning_lead_hours,
            ),
            limit_reset_notifications_enabled: raw.limit_reset_notifications_enabled,
            codex_reset_credit_expiry_notifications_enabled: raw
                .codex_reset_credit_expiry_notifications_enabled,
            upcoming_reset_notifications_enabled: raw.upcoming_reset_notifications_enabled,
            credential_expiry_notifications_enabled: raw.credential_expiry_notifications_enabled,
            session_quota_notifications_enabled: raw
                .session_quota_notifications_enabled
                .unwrap_or(raw.show_notifications),
            show_pace: raw.show_pace,
            menu_bar_display_mode: raw.menu_bar_display_mode,
            overview_layout: normalize_overview_layout(&raw.overview_layout),
            show_all_token_accounts_in_menu: raw.show_all_token_accounts_in_menu,
            provider_configs,
            disable_keychain_access: raw.disable_keychain_access,
            hide_personal_info: raw.hide_personal_info,
            update_channel: raw.update_channel,
            provider_metrics: canonicalize_provider_metrics(raw.provider_metrics),
            provider_order: if raw.provider_order.is_empty() {
                Vec::new()
            } else {
                normalize_provider_order(&raw.provider_order)
            },
            global_shortcut: raw.global_shortcut,
            switcher_shortcuts: sanitize_switcher_shortcuts(raw.switcher_shortcuts),
            codex_custom_sessions_dirs: raw.codex_custom_sessions_dirs,
            antigravity_additional_profile_homes: raw.antigravity_additional_profile_homes,
            agent_sessions_enabled: raw.agent_sessions_enabled,
            agent_sessions_local_only: raw.agent_sessions_local_only,
            stay_awake_enabled: raw.stay_awake_enabled,
            agent_session_ssh_hosts: raw.agent_session_ssh_hosts,
            hooks_enabled: raw.hooks_enabled,
            http_proxy_enabled: raw.http_proxy_enabled,
            http_proxy_url: raw.http_proxy_url,
            http_proxy_username: raw.http_proxy_username,
            http_proxy_password: raw.http_proxy_password,
            auto_download_updates: raw.auto_download_updates,
            install_updates_on_quit: raw.install_updates_on_quit,
            ui_language: raw.ui_language,
            ui_language_follows_system: raw.ui_language_follows_system,
            theme: raw.theme,
            window_scale_percent: clamp_window_scale_percent(raw.window_scale_percent),
            tray_scale_percent: clamp_tray_scale_percent(raw.tray_scale_percent),
            tray_panel_style: normalize_tray_panel_style(&raw.tray_panel_style),
            tray_panel_width: clamp_tray_panel_width(raw.tray_panel_width),
            tray_panel_always_on_top: raw.tray_panel_always_on_top,
            tray_panel_movable: raw.tray_panel_movable,
            tray_panel_keep_height: raw.tray_panel_keep_height,
            powertoys_status_pipe_enabled: raw.powertoys_status_pipe_enabled,
            share_usage_with_cli: raw.share_usage_with_cli,
            error_reporting_enabled: raw.error_reporting_enabled,
            error_reporting_prompted: raw.error_reporting_prompted,
            float_bar_enabled: raw.float_bar_enabled,
            float_bar_opacity: clamp_float_bar_opacity(raw.float_bar_opacity),
            float_bar_scale: clamp_float_bar_scale(raw.float_bar_scale),
            float_bar_orientation: normalize_float_bar_orientation(&raw.float_bar_orientation),
            float_bar_style: normalize_float_bar_style(&raw.float_bar_style),
            float_bar_click_through: raw.float_bar_click_through,
            float_bar_provider_ids: canonicalize_provider_id_list(raw.float_bar_provider_ids),
            float_bar_dark_text: raw.float_bar_dark_text,
            float_bar_show_reset_inline: raw.float_bar_show_reset_inline,
            float_bar_show_cost: raw.float_bar_show_cost,
            spend_activity_view_mode: normalize_spend_activity_view_mode(
                &raw.spend_activity_view_mode,
            ),
            float_bar_show_weekly: raw.float_bar_show_weekly,
            float_bar_use_provider_order: raw.float_bar_use_provider_order,
            promote_tray_icon: raw.promote_tray_icon,
            claude_daily_routines_usage_visible: raw.claude_daily_routines_usage_visible,
            claude_allow_reading_claude_code_credentials: raw
                .claude_allow_reading_claude_code_credentials,
            weekly_progress_work_days: normalize_weekly_progress_work_days(
                raw.weekly_progress_work_days,
            ),
            alibaba_token_plan_region: {
                let trimmed = raw.alibaba_token_plan_region.trim();
                if trimmed.is_empty() {
                    "cn".to_string()
                } else {
                    trimmed.to_string()
                }
            },
            cost_summary_display_style: raw.cost_summary_display_style,
            open_codex_usage_logs_enabled: raw.open_codex_usage_logs_enabled,
            hide_native_codex_cost_when_open_codex_present: raw
                .hide_native_codex_cost_when_open_codex_present,
            codex_external_oauth_sources_allowed: raw.codex_external_oauth_sources_allowed,
            legacy_usage_thresholds_pending,
            load_state: super::SettingsLoadState::default(),
            cost_reporting_period: raw.cost_reporting_period,
            cost_usage_bucket_time_zone: super::normalize_cost_usage_bucket_time_zone(
                &raw.cost_usage_bucket_time_zone,
            ),
            cost_usage_enabled: raw.cost_usage_enabled,
            spend_dashboard_period: raw
                .spend_dashboard_period
                .unwrap_or(raw.cost_reporting_period),
            spend_dashboard_hidden_source_ids: super::normalize_spend_dashboard_hidden_source_ids(
                raw.spend_dashboard_hidden_source_ids,
            ),
        }
    }
}

/// A hand-edited or stale stored map must not break loading: an invalid map
/// falls back to the defaults (empty overrides).
fn sanitize_switcher_shortcuts(stored: BTreeMap<String, String>) -> BTreeMap<String, String> {
    crate::switcher_shortcuts::normalize_overrides(&stored).unwrap_or_else(|error| {
        tracing::warn!("Ignoring invalid switcher shortcuts in settings: {error}");
        BTreeMap::new()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_time_show_both_round_trips_through_raw_settings() {
        let settings = Settings {
            reset_time_relative: false,
            reset_time_show_both: true,
            ..Settings::default()
        };
        let json = serde_json::to_string(&settings).expect("serialize settings");
        let loaded: Settings = serde_json::from_str(&json).expect("load settings");
        assert!(!loaded.reset_time_relative);
        assert!(loaded.reset_time_show_both);

        let document = PreferencesDocument::from_settings(&settings).expect("export preferences");
        let mut target = Settings::default();
        document.apply_to(&mut target).expect("import preferences");
        assert!(target.reset_time_show_both);
        assert!(!target.reset_time_relative);
    }

    #[test]
    fn reset_time_show_both_defaults_off_for_existing_settings_files() {
        let loaded: Settings =
            serde_json::from_str(r#"{"reset_time_relative": false}"#).expect("load settings");
        assert!(!loaded.reset_time_relative);
        assert!(!loaded.reset_time_show_both);
    }
}
