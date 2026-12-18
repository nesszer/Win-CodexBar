//! Pure tray presentation policy shared by the native tray surfaces.

use crate::commands::{ProviderUsageSnapshot, RateWindowSnapshot};
use chrono::{DateTime, Utc};
use codexbar::core::{IconLane, ProviderId, UsagePace};
use codexbar::settings::{Language, MetricPreference, Settings, TrayIconMode};
use codexbar::tray::{
    TrayPaceColor, render_bar_icon_rgba_tinted, render_estimated_percent_icon_rgba_tinted,
    render_percent_icon_rgba_tinted, render_stacked_bar_icon_rgba_tinted,
    render_stacked_bars_icon_rgba_tinted,
};

/// Opt-in provider accent for a tray meter (`menu_bar_color_by_provider`).
type ProviderRgb = (u8, u8, u8);

#[derive(Debug, Clone, Copy, PartialEq)]
enum TrayIconPlan {
    Bars {
        primary_percent: f64,
        secondary_percent: Option<f64>,
        has_error: bool,
        provider_tint: Option<ProviderRgb>,
    },
    /// The same session and weekly windows as `Bars`, drawn as equal rows.
    StackedBars {
        primary_percent: f64,
        secondary_percent: Option<f64>,
        has_error: bool,
        provider_tint: Option<ProviderRgb>,
    },
    Percent {
        percent: f64,
        has_error: bool,
        provider_tint: Option<ProviderRgb>,
        /// The selected provider's quota is a local estimate; draw ~.
        estimated: bool,
    },
    Stacked {
        top_percent: f64,
        bottom_percent: f64,
        has_error: bool,
        top_tint: Option<ProviderRgb>,
        bottom_tint: Option<ProviderRgb>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayStatusKey {
    Summary,
    Provider,
}

#[derive(Debug, Clone, Copy)]
struct TrayStatusRow<'a> {
    key: TrayStatusKey,
    snapshot: &'a ProviderUsageSnapshot,
}

/// Fully resolved tray presentation, independent of Tauri and operating-system state.
///
/// The plan is the single policy boundary for provider ordering, mode-specific
/// selection, metric selection, status rows, and icon renderer choice.
pub(crate) struct TrayPresentationPlan<'a> {
    settings: &'a Settings,
    icon: TrayIconPlan,
    /// Optional pace tint for the single-provider bar and percent icons
    /// (upstream 0.59.0 pace colors). Stacked icons keep usage-level colours.
    icon_pace: Option<TrayPaceColor>,
    status_rows: Vec<TrayStatusRow<'a>>,
    rates_cache: Option<&'a crate::commands::CurrencyRateCache>,
}

impl<'a> TrayPresentationPlan<'a> {
    pub(crate) fn resolve(
        settings: &'a Settings,
        snapshots: &'a [ProviderUsageSnapshot],
        rates_cache: Option<&'a crate::commands::CurrencyRateCache>,
    ) -> Self {
        Self::resolve_at(settings, snapshots, rates_cache, Utc::now())
    }

    /// [`Self::resolve`] with the pace tint scored at `now`.
    pub(crate) fn resolve_at(
        settings: &'a Settings,
        snapshots: &'a [ProviderUsageSnapshot],
        rates_cache: Option<&'a crate::commands::CurrencyRateCache>,
        now: DateTime<Utc>,
    ) -> Self {
        let ordered = ordered_snapshot_refs(settings, snapshots);
        let healthy = ordered
            .into_iter()
            .filter(|snapshot| snapshot.error.is_none())
            .collect::<Vec<_>>();
        let has_error = healthy.is_empty() && !snapshots.is_empty();
        // The retired Display mode "minimal" is folded into this flag once on load.
        let prefer_highest = settings.menu_bar_shows_highest_usage;
        let selected = pick_tray_provider(&healthy, prefer_highest, settings, now);
        let icon_pace = tray_pace_color(settings, selected, now);
        let single_tint = provider_tint(settings, selected);
        let quota_estimated = selected.is_some_and(|snapshot| snapshot.quota_estimated);

        let (icon, status_rows) = match settings.tray_icon_mode {
            TrayIconMode::Stacked => {
                if let Some((top, bottom)) = pick_stacked_tray_providers(&healthy, settings) {
                    (
                        TrayIconPlan::Stacked {
                            top_percent: selected_tray_percents_at(top, settings, now).0,
                            bottom_percent: selected_tray_percents_at(bottom, settings, now).0,
                            has_error,
                            top_tint: provider_tint(settings, Some(top)),
                            bottom_tint: provider_tint(settings, Some(bottom)),
                        },
                        vec![
                            TrayStatusRow {
                                key: TrayStatusKey::Provider,
                                snapshot: top,
                            },
                            TrayStatusRow {
                                key: TrayStatusKey::Provider,
                                snapshot: bottom,
                            },
                        ],
                    )
                } else {
                    let percents = selected
                        .map(|snapshot| selected_tray_percents_at(snapshot, settings, now))
                        .unwrap_or((0.0, None));
                    let rows = healthy
                        .first()
                        .map(|snapshot| TrayStatusRow {
                            key: TrayStatusKey::Provider,
                            snapshot,
                        })
                        .into_iter()
                        .collect();
                    (
                        resolve_single_provider_icon_plan(
                            settings,
                            percents.0,
                            percents.1,
                            has_error,
                            single_tint,
                            quota_estimated,
                        ),
                        rows,
                    )
                }
            }
            TrayIconMode::PerProvider => {
                let percents = selected
                    .map(|snapshot| selected_tray_percents_at(snapshot, settings, now))
                    .unwrap_or_else(|| fallback_percents(&healthy, settings, now));
                let rows = healthy
                    .iter()
                    .copied()
                    .map(|snapshot| TrayStatusRow {
                        key: TrayStatusKey::Provider,
                        snapshot,
                    })
                    .collect();
                (
                    resolve_single_provider_icon_plan(
                        settings,
                        percents.0,
                        percents.1,
                        has_error,
                        single_tint,
                        quota_estimated,
                    ),
                    rows,
                )
            }
            TrayIconMode::Single => {
                let percents = selected
                    .map(|snapshot| selected_tray_percents_at(snapshot, settings, now))
                    .unwrap_or_else(|| fallback_percents(&healthy, settings, now));
                let rows = selected
                    .map(|snapshot| TrayStatusRow {
                        key: TrayStatusKey::Summary,
                        snapshot,
                    })
                    .into_iter()
                    .collect();
                (
                    resolve_single_provider_icon_plan(
                        settings,
                        percents.0,
                        percents.1,
                        has_error,
                        single_tint,
                        quota_estimated,
                    ),
                    rows,
                )
            }
        };

        let icon_pace = match icon {
            TrayIconPlan::Stacked { .. } => None,
            TrayIconPlan::Bars { .. }
            | TrayIconPlan::StackedBars { .. }
            | TrayIconPlan::Percent { .. } => icon_pace,
        };

        Self {
            settings,
            icon,
            icon_pace,
            status_rows,
            rates_cache,
        }
    }

    pub(crate) fn render_icon(&self) -> (Vec<u8>, u32, u32) {
        match self.icon {
            TrayIconPlan::Bars {
                primary_percent,
                secondary_percent,
                has_error,
                provider_tint,
            } => render_bar_icon_rgba_tinted(
                primary_percent,
                secondary_percent,
                has_error,
                self.icon_pace,
                provider_tint,
            ),
            TrayIconPlan::Percent {
                percent,
                has_error,
                provider_tint,
                estimated,
            } => {
                if estimated {
                    render_estimated_percent_icon_rgba_tinted(
                        percent,
                        has_error,
                        self.icon_pace,
                        provider_tint,
                    )
                } else {
                    render_percent_icon_rgba_tinted(
                        percent,
                        has_error,
                        self.icon_pace,
                        provider_tint,
                    )
                }
            }
            TrayIconPlan::StackedBars {
                primary_percent,
                secondary_percent,
                has_error,
                provider_tint,
            } => render_stacked_bars_icon_rgba_tinted(
                primary_percent,
                secondary_percent,
                has_error,
                self.icon_pace,
                provider_tint,
            ),
            TrayIconPlan::Stacked {
                top_percent,
                bottom_percent,
                has_error,
                top_tint,
                bottom_tint,
            } => render_stacked_bar_icon_rgba_tinted(
                top_percent,
                bottom_percent,
                has_error,
                top_tint,
                bottom_tint,
            ),
        }
    }

    pub(crate) fn status_labels(&self, language: Language) -> Vec<(String, String)> {
        self.status_rows
            .iter()
            .map(|row| {
                let (_, label) =
                    provider_status_label(row.snapshot, self.settings, language, self.rates_cache);
                let key = match row.key {
                    TrayStatusKey::Summary => "status_summary".to_string(),
                    TrayStatusKey::Provider => row.snapshot.provider_id.clone(),
                };
                (key, label)
            })
            .collect()
    }
}

fn resolve_single_provider_icon_plan(
    settings: &Settings,
    primary_percent: f64,
    secondary_percent: Option<f64>,
    has_error: bool,
    provider_tint: Option<ProviderRgb>,
    estimated: bool,
) -> TrayIconPlan {
    use codexbar::settings::MenuBarIconStyle;
    match settings.menu_bar_icon_style {
        MenuBarIconStyle::Percent => TrayIconPlan::Percent {
            percent: primary_percent,
            has_error,
            provider_tint,
            estimated,
        },
        MenuBarIconStyle::StackedBars => TrayIconPlan::StackedBars {
            primary_percent,
            secondary_percent,
            has_error,
            provider_tint,
        },
        MenuBarIconStyle::Bars => TrayIconPlan::Bars {
            primary_percent,
            secondary_percent,
            has_error,
            provider_tint,
        },
    }
}

/// Accent tint for the meter of `snapshot` (upstream "Color by provider").
///
/// Opt-in through `menu_bar_color_by_provider`. Uses the effective accent, so
/// a per-provider override applies too. A malformed override yields no tint.
/// Legibility against the tray canvas is checked by the renderer.
fn provider_tint(
    settings: &Settings,
    snapshot: Option<&ProviderUsageSnapshot>,
) -> Option<ProviderRgb> {
    if !settings.menu_bar_color_by_provider {
        return None;
    }
    let id = ProviderId::from_cli_name(&snapshot?.provider_id)?;
    parse_hex_rgb(&settings.effective_accent_color(id))
}

/// Parse `#RRGGBB` (the leading `#` is optional and case is ignored).
fn parse_hex_rgb(value: &str) -> Option<ProviderRgb> {
    let hex = value.trim().strip_prefix('#').unwrap_or(value.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
    Some((channel(0..2)?, channel(2..4)?, channel(4..6)?))
}

/// Pace tint for the provider that drives a single-provider tray icon.
///
/// Opt-in through `menu_bar_color_pace`; on-track and unknown stages keep the
/// normal usage-level colour. The pace comes from the menu bar pace window
/// (upstream `menuBarPaceWindow`, StatusItemController+Animation.swift
/// :1207-1225): the lane the provider declares, or else the window the icon
/// draws for the selected metric.
fn tray_pace_color(
    settings: &Settings,
    selected: Option<&ProviderUsageSnapshot>,
    now: DateTime<Utc>,
) -> Option<TrayPaceColor> {
    if !settings.menu_bar_color_pace {
        return None;
    }
    let snapshot = selected?;
    let window = menu_bar_pace_window(snapshot, settings, now)?;
    let pace = menu_bar_pace(snapshot, &window, settings.weekly_progress_work_days, now)?;
    TrayPaceColor::from_stage(crate::commands::pace::stage_str(pace.stage))
}

/// Window the menu bar pace is scored on. A provider-declared lane wins over
/// the selected metric; a missing declared lane gives no pace.
fn menu_bar_pace_window(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    now: DateTime<Utc>,
) -> Option<RateWindowSnapshot> {
    let declared = ProviderId::from_cli_name(&snapshot.provider_id)
        .and_then(|id| codexbar::providers::instantiate_provider(id).menu_bar_pace_lane());
    match declared {
        Some(IconLane::Primary) => Some(snapshot.primary.clone()),
        Some(IconLane::Secondary) => snapshot.secondary.clone(),
        None => {
            Some(crate::usage_metric::selected_usage_icon_windows_at(snapshot, settings, now).0)
        }
    }
}

/// Generic branch of upstream `UsageStore.weeklyPace`
/// (UsageStore+HistoricalPace.swift:8-64): the fetch must allow pace and the
/// window must have quota left and its own length (no 7-day fallback). A
/// monthly sentinel resolves to the real calendar cycle first
/// (`paceWindowForElapsedEligibility`, :118-124), and a pace expecting less
/// than 3% use is dropped.
fn menu_bar_pace(
    snapshot: &ProviderUsageSnapshot,
    window: &RateWindowSnapshot,
    work_days: Option<u8>,
    now: DateTime<Utc>,
) -> Option<UsagePace> {
    const MINIMUM_EXPECTED_PERCENT: f64 = 3.0;
    if !snapshot.pace_authoritative || window.is_informational {
        return None;
    }
    window.window_minutes?;
    let rate_window = window.to_rate_window();
    if rate_window.remaining_percent() <= 0.0 {
        return None;
    }
    let pace_window = match ProviderId::from_cli_name(&snapshot.provider_id) {
        Some(id) => id
            .pace_capability()
            .resolved_reset_window_for_pace(&rate_window),
        None => rate_window,
    };
    let pace = UsagePace::weekly(
        &pace_window,
        Some(now),
        crate::commands::pace::WEEKLY_FALLBACK_MINUTES,
        work_days,
    )?;
    (pace.expected_used_percent >= MINIMUM_EXPECTED_PERCENT).then_some(pace)
}

fn fallback_percents(
    healthy: &[&ProviderUsageSnapshot],
    settings: &Settings,
    now: DateTime<Utc>,
) -> (f64, Option<f64>) {
    (
        healthy
            .iter()
            .map(|snapshot| selected_tray_percents_at(snapshot, settings, now).0)
            .fold(0.0_f64, f64::max),
        None,
    )
}

fn ordered_snapshot_refs<'a>(
    settings: &Settings,
    snapshots: &'a [ProviderUsageSnapshot],
) -> Vec<&'a ProviderUsageSnapshot> {
    let order = settings
        .provider_display_order_names()
        .into_iter()
        .enumerate()
        .map(|(index, provider_id)| (provider_id, index))
        .collect::<std::collections::HashMap<_, _>>();
    let mut ordered = snapshots.iter().collect::<Vec<_>>();
    ordered.sort_by(|a, b| {
        let a_order = order.get(&a.provider_id);
        let b_order = order.get(&b.provider_id);
        match (a_order, b_order) {
            (Some(a_order), Some(b_order)) if a_order != b_order => a_order.cmp(b_order),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            _ => a.display_name.cmp(&b.display_name),
        }
    });
    ordered
}

pub(crate) fn provider_status_label(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    language: Language,
    rates_cache: Option<&crate::commands::CurrencyRateCache>,
) -> (String, String) {
    let label = metric_status_label(snapshot, settings, language, rates_cache);
    (
        snapshot.provider_id.clone(),
        format!("{} {}", snapshot.display_name, label),
    )
}

/// Status text for the provider's chosen menu bar metric, shared by the tray
/// status row and the tray tooltip so both read the same allowance.
pub(crate) fn metric_status_label(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    language: Language,
    rates_cache: Option<&crate::commands::CurrencyRateCache>,
) -> String {
    let preference = ProviderId::from_cli_name(&snapshot.provider_id)
        .map(|id| settings.get_provider_metric(id))
        .unwrap_or_default();
    // A monthly plan with a cost reading shows the spend amount, not a percent.
    if preference == MetricPreference::MonthlyPlan
        && let Some(cost) = snapshot.cost.as_ref()
    {
        // Converts to the Display currency like the rest of the app. The
        // conversion reads the currency cache with `try_lock`, so it never blocks
        // an async tray refresh; a busy cache falls back to persisted rates.
        return crate::commands::format_cost_amount(cost, rates_cache);
    }
    named_extra_status(
        snapshot,
        &preference,
        settings.show_as_used,
        language,
        settings.reset_time_relative,
    )
    .or_else(|| tokens_per_minute_status(snapshot, settings, language))
    .or_else(|| balance_only_status_text(snapshot))
    .or_else(|| balance_status_label(snapshot))
    .or_else(|| hidden_primary_status_label(snapshot, settings, language))
    .or_else(|| automatic_lane_status_label(snapshot, settings, language))
    .or_else(|| prepaid_wallet_status_label(snapshot, settings))
    .unwrap_or_else(|| {
        headline_status_label(
            snapshot,
            settings.show_as_used,
            language,
            settings.reset_time_relative,
        )
    })
}

/// Status text when the primary is a hidden placeholder for an unmeasured
/// lane (a weekly-only Claude plan's "No active 5h session"): the
/// measured lane the tray icon draws, led by its lane title when exactly one
/// lane matches ("Weekly 60% left").
///
/// Only a hidden synthetic placeholder (`is_placeholder`, set by
/// `RateWindow::no_active_session()`) is such a notice. Other hidden
/// informational rows hold the provider's value or label ("Balance: $12.00",
/// "Spend: $3.10", "Account plan") and keep today's headline text, as do
/// visible informational rows.
fn hidden_primary_status_label(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    language: Language,
) -> Option<String> {
    let primary = &snapshot.primary;
    if !(primary.is_informational && primary.hidden_on_card && primary.is_placeholder) {
        return None;
    }
    let window = crate::usage_metric::selected_usage_window(snapshot, settings);
    if window.is_informational {
        return None;
    }
    let label = crate::commands::compact_tray_status_label(
        &window,
        language,
        settings.show_as_used,
        settings.reset_time_relative,
    );
    let label = if snapshot.quota_estimated {
        format!("~{label}")
    } else {
        label
    };
    Some(match lane_title(snapshot, &window) {
        Some(lane) => {
            let title = lane_title_text(snapshot, language, lane);
            format!("{title} {label}")
        }
        None => label,
    })
}

/// Status text when the Automatic metric selects a lane other than the
/// headline the fallback would label. The tray icon draws the primary lane
/// of [`crate::usage_metric::selected_usage_icon_windows_at`], which under
/// Automatic can be a different lane than [`headline_window`] (a tighter
/// Weekly beside a roomier session), so the text names that window the same
/// way [`hidden_primary_status_label`] does ("Weekly 60% left"). A provider
/// with declared icon lanes keeps its own primary lane there, so its label
/// stays the headline text.
///
/// An informational headline (a balance or notice) and an informational
/// selection keep the headline text, as does a selection that is the
/// headline window itself and every explicit metric choice.
fn automatic_lane_status_label(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    language: Language,
) -> Option<String> {
    let preference = ProviderId::from_cli_name(&snapshot.provider_id)
        .map(|id| settings.get_provider_metric(id))
        .unwrap_or_default();
    if preference != MetricPreference::Automatic {
        return None;
    }
    let headline = headline_window(snapshot);
    if headline.is_informational {
        return None;
    }
    let window =
        crate::usage_metric::selected_usage_icon_windows_at(snapshot, settings, Utc::now()).0;
    if window.is_informational || crate::usage_metric::same_window(&window, headline) {
        return None;
    }
    let label = crate::commands::compact_tray_status_label(
        &window,
        language,
        settings.show_as_used,
        settings.reset_time_relative,
    );
    let label = if snapshot.quota_estimated {
        format!("~{label}")
    } else {
        label
    };
    Some(match lane_title(snapshot, &window) {
        Some(lane) => {
            let title = lane_title_text(snapshot, language, lane);
            format!("{title} {label}")
        }
        None => label,
    })
}

/// A lane title matched to the selected window, tagged with whether it
/// labels the secondary lane — the only lane that can carry a provider-owned
/// locale key.
struct LaneTitle<'a> {
    title: &'a str,
    secondary: bool,
}

/// Title of the one snapshot lane `window` was selected from. `None` when
/// no lane or more than one lane matches (a Sonnet lane equal to Weekly), or
/// when the matching lane has no title (the model-specific lane).
fn lane_title<'a>(
    snapshot: &'a ProviderUsageSnapshot,
    window: &RateWindowSnapshot,
) -> Option<LaneTitle<'a>> {
    let lanes = [
        (
            snapshot.secondary.as_ref(),
            snapshot.secondary_label.as_deref(),
            true,
        ),
        (snapshot.model_specific.as_ref(), None, false),
        (
            snapshot.tertiary.as_ref(),
            snapshot.tertiary_label.as_deref(),
            false,
        ),
    ]
    .into_iter()
    .filter_map(|(lane, title, secondary)| lane.map(|lane| (secondary, lane, title)))
    .chain(
        snapshot
            .extra_rate_windows
            .iter()
            .map(|extra| (false, &extra.window, Some(extra.title.as_str()))),
    );
    let mut matches = lanes.filter(|(_, lane, _)| crate::usage_metric::same_window(lane, window));
    let (secondary, _, title) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    title
        .filter(|title| !title.trim().is_empty())
        .map(|title| LaneTitle { title, secondary })
}

/// Display text for a matched lane title: the secondary lane's provider
/// locale key when it names one, else the localized session/weekly/monthly
/// word (the same mapping as the webview's `localizeWindowLabel`), else the
/// provider's custom title unchanged.
fn lane_title_text(
    snapshot: &ProviderUsageSnapshot,
    language: Language,
    lane: LaneTitle<'_>,
) -> String {
    use codexbar::locale::{LocaleKey, get_text};
    if lane.secondary
        && let Some(key) = snapshot.secondary_label_key.as_deref().and_then(|name| {
            LocaleKey::ALL
                .iter()
                .find_map(|entry| (entry.1 == name).then_some(entry.0))
        })
    {
        return get_text(language, key);
    }
    let title = lane.title.trim();
    let key = if title.eq_ignore_ascii_case("session") {
        Some(LocaleKey::ProviderSessionLabel)
    } else if title.eq_ignore_ascii_case("weekly") {
        Some(LocaleKey::ProviderWeeklyLabel)
    } else if title.eq_ignore_ascii_case("monthly") {
        Some(LocaleKey::ProviderMonthly)
    } else {
        None
    };
    key.map_or_else(|| lane.title.to_string(), |key| get_text(language, key))
}

/// Compact status text for [`headline_window`]. A locally estimated quota
/// gets a leading `~` so it never reads as a provider-reported meter.
pub(crate) fn headline_status_label(
    snapshot: &ProviderUsageSnapshot,
    show_as_used: bool,
    language: Language,
    reset_time_relative: bool,
) -> String {
    let window = headline_window(snapshot);
    let label = crate::commands::compact_tray_status_label(
        window,
        language,
        show_as_used,
        reset_time_relative,
    );
    if snapshot.quota_estimated && !window.is_informational {
        format!("~{label}")
    } else {
        label
    }
}

/// Tray status text for a named extra allowance metric (upstream 0.73.0
/// #4269): the allowance's own label before its reading, and an en dash when
/// the snapshot has no reading, so a real 0% never reads as unknown. `None`
/// when the metric is not a named extra this provider declares. A known
/// reading on a locally estimated quota gets the same `~` as the headline.
pub(crate) fn named_extra_status(
    snapshot: &ProviderUsageSnapshot,
    preference: &MetricPreference,
    show_as_used: bool,
    language: Language,
    reset_time_relative: bool,
) -> Option<String> {
    let provider = ProviderId::from_cli_name(&snapshot.provider_id)?;
    let declared = provider.named_extra_metric(preference.named_extra_id()?)?;
    let extra = snapshot
        .extra_rate_windows
        .iter()
        .find(|extra| extra.id == declared.id);
    let title = extra
        .map(|extra| extra.title.as_str())
        .filter(|title| !title.trim().is_empty())
        .unwrap_or(declared.label);
    let reading = crate::usage_metric::named_extra_reading(snapshot, declared)
        .map(|window| {
            let label = crate::commands::compact_tray_status_label(
                window,
                language,
                show_as_used,
                reset_time_relative,
            );
            if snapshot.quota_estimated {
                format!("~{label}")
            } else {
                label
            }
        })
        .unwrap_or_else(|| "\u{2013}".to_string());
    Some(format!("{title} {reading}"))
}

/// Tray status text for the Tokens/min metric: the latest reported minute
/// ("12K/min"), or an explicit unavailable label when no minute has been
/// reported (Live usage off, no Admin key, or nothing complete yet). `None`
/// when the provider's metric is not Tokens/min or the provider cannot report
/// a rate, so a saved value never leaks onto another provider's row.
pub(crate) fn tokens_per_minute_status(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    language: Language,
) -> Option<String> {
    let provider = ProviderId::from_cli_name(&snapshot.provider_id)?;
    if !provider.reports_tokens_per_minute()
        || settings.get_provider_metric(provider) != MetricPreference::TokensPerMinute
    {
        return None;
    }
    Some(
        match snapshot
            .throughput
            .as_ref()
            .and_then(|throughput| throughput.latest_tokens_per_minute)
        {
            Some(tokens) => codexbar::core::tokens_per_minute_label(tokens),
            None => codexbar::locale::get_text(
                language,
                codexbar::locale::LocaleKey::TrayTokensPerMinuteUnavailable,
            ),
        },
    )
}

/// Automatic status text for a provider whose only reading is a prepaid
/// wallet (upstream #5134, Grok): the wallet amount in place of the
/// informational headline ("Usage unavailable"). Opt-in per provider through
/// `prepaid_balance_in_auto_status`. A headline with a quota meter, and any
/// other metric preference, keep their own text.
fn prepaid_wallet_status_label(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
) -> Option<String> {
    let provider = ProviderId::from_cli_name(&snapshot.provider_id)?;
    if !provider.shows_prepaid_balance_in_auto_status()
        || settings.get_provider_metric(provider) != MetricPreference::Automatic
        || !headline_window(snapshot).is_informational
    {
        return None;
    }
    let cost = snapshot.cost.as_ref()?;
    let balance = cost.balance.filter(|balance| balance.is_finite())?;
    Some(
        cost.formatted_balance
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| codexbar::core::format_currency(balance, &cost.currency_code)),
    )
}

/// Balance text for a balance-only provider (upstream
/// `ProviderMetadata.balanceOnly`), such as DeepSeek's account balance. The
/// headline window carries no quota length or reset, so its description is the
/// balance itself. `None` for metered providers and when no text was reported.
pub(crate) fn balance_only_status_text(snapshot: &ProviderUsageSnapshot) -> Option<String> {
    let provider = ProviderId::from_cli_name(&snapshot.provider_id)?;
    if !provider.is_balance_only() {
        return None;
    }
    let headline = headline_window(snapshot);
    if !headline.is_informational
        && (headline.window_minutes.is_some() || headline.resets_at.is_some())
    {
        return None;
    }
    headline
        .reset_description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Upstream #5308: a balance-only provider whose headline is only a binary
/// availability flag is not a quota. The headline must be the balance text (see
/// [`balance_only_status_text`]), carry no window length or reset, sit at 0% or
/// 100% used, and have no other lanes. Its tray icon is then the neutral dash
/// instead of a full or empty meter. Real windows keep their meter.
pub(crate) fn uses_neutral_balance_glyph(snapshot: &ProviderUsageSnapshot) -> bool {
    let headline = &snapshot.primary;
    balance_only_status_text(snapshot).is_some()
        && headline.window_minutes.is_none()
        && headline.resets_at.is_none()
        && (headline.used_percent <= 0.0 || headline.used_percent >= 100.0)
        && snapshot.secondary.is_none()
        && snapshot.tertiary.is_none()
        && snapshot.extra_rate_windows.is_empty()
}

/// Balance text for a balance-carrying provider whose headline window is
/// informational (no monthly meter), such as `$6.76` for Nous Portal or the
/// LithosAI prepaid balance. It is the first reported `display_details` row in
/// the provider's declared order (upstream #4319, #4240). `None` when the
/// headline is a real meter, which keeps its percentage, or when the provider
/// declares or reports no balance.
pub(crate) fn balance_status_label(snapshot: &ProviderUsageSnapshot) -> Option<String> {
    let provider = ProviderId::from_cli_name(&snapshot.provider_id)?;
    let ids = provider.balance_display_detail_ids();
    if ids.is_empty() || !headline_window(snapshot).is_informational {
        return None;
    }
    ids.iter().find_map(|id| {
        snapshot
            .display_details
            .iter()
            .find(|detail| detail.id == *id && !detail.value.trim().is_empty())
            .map(|detail| detail.value.trim().to_string())
    })
}

/// Window that headline tray surfaces should label for a provider.
pub(crate) fn headline_window(snapshot: &ProviderUsageSnapshot) -> &RateWindowSnapshot {
    if snapshot.provider_id == "codex" {
        codex_lane_headline_window(snapshot)
    } else if snapshot.primary.is_informational {
        // Provider-declared icon lanes (Doubao Agent Plan) stand in for an
        // absent core session, matching the tray icon.
        crate::usage_metric::icon_fallback_window(snapshot, codexbar::core::IconLane::Primary)
            .unwrap_or(&snapshot.primary)
    } else {
        &snapshot.primary
    }
}

/// Pick the first non-informational Codex lane in session, weekly, monthly order.
pub(crate) fn codex_lane_headline_window(snapshot: &ProviderUsageSnapshot) -> &RateWindowSnapshot {
    if !snapshot.primary.is_informational {
        return &snapshot.primary;
    }
    if let Some(ref secondary) = snapshot.secondary
        && !secondary.is_informational
    {
        return secondary;
    }
    if let Some(ref tertiary) = snapshot.tertiary
        && !tertiary.is_informational
    {
        return tertiary;
    }
    &snapshot.primary
}

/// Resolve a stable top/bottom pair while retaining stale saved preferences.
fn pick_stacked_tray_providers<'a>(
    healthy: &[&'a ProviderUsageSnapshot],
    settings: &Settings,
) -> Option<(&'a ProviderUsageSnapshot, &'a ProviderUsageSnapshot)> {
    if healthy.len() < 2 {
        return None;
    }

    let preferred = |provider_id: Option<&str>| {
        provider_id.and_then(|id| {
            healthy
                .iter()
                .copied()
                .find(|snapshot| snapshot.provider_id == id)
        })
    };
    let preferred_bottom = preferred(settings.stacked_tray_bottom_provider.as_deref());
    let top = preferred(settings.stacked_tray_top_provider.as_deref()).or_else(|| {
        healthy.iter().copied().find(|snapshot| {
            preferred_bottom.map(|bottom| bottom.provider_id.as_str())
                != Some(snapshot.provider_id.as_str())
        })
    })?;
    let bottom = preferred_bottom
        .filter(|snapshot| snapshot.provider_id != top.provider_id)
        .or_else(|| {
            healthy
                .iter()
                .copied()
                .find(|snapshot| snapshot.provider_id != top.provider_id)
        })?;

    Some((top, bottom))
}

/// The first healthy provider, or with `prefer_highest` the one whose
/// selected metric is closest to depletion. Equal ranks keep display order.
pub(crate) fn pick_tray_provider<'a>(
    healthy: &[&'a ProviderUsageSnapshot],
    prefer_highest: bool,
    settings: &Settings,
    now: DateTime<Utc>,
) -> Option<&'a ProviderUsageSnapshot> {
    if !prefer_highest {
        return healthy.first().copied();
    }
    healthy
        .iter()
        .copied()
        .map(|snapshot| {
            (
                snapshot,
                crate::usage_metric::highest_usage_rank(snapshot, settings, now),
            )
        })
        .fold(
            None,
            |best: Option<(_, crate::usage_metric::AutomaticRank)>, candidate| match best {
                Some(best) if !candidate.1.outranks(&best.1) => Some(best),
                _ => Some(candidate),
            },
        )
        .map(|(snapshot, _)| snapshot)
}

#[cfg(test)]
pub(crate) fn selected_tray_percents(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
) -> (f64, Option<f64>) {
    selected_tray_percents_at(snapshot, settings, Utc::now())
}

fn selected_tray_percents_at(
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    now: DateTime<Utc>,
) -> (f64, Option<f64>) {
    if uses_neutral_balance_glyph(snapshot) {
        // A balance is not a quota meter, so draw the neutral dash (upstream #5308).
        return (codexbar::tray::UNKNOWN_PERCENT, None);
    }
    let (selected, companion) =
        crate::usage_metric::selected_usage_icon_windows_at(snapshot, settings, now);
    let primary = if crate::usage_metric::selected_named_extra_is_unknown(snapshot, settings) {
        codexbar::tray::UNKNOWN_PERCENT
    } else {
        display_metric_percent(&selected, settings.show_as_used)
    };
    (
        primary,
        companion
            .as_ref()
            .map(|window| display_metric_percent(window, settings.show_as_used)),
    )
}

pub(crate) fn display_metric_percent(window: &RateWindowSnapshot, show_as_used: bool) -> f64 {
    if window.is_informational {
        return 0.0;
    }
    if window.is_exhausted || window.used_percent >= 100.0 {
        return if show_as_used { 100.0 } else { 0.0 };
    }

    let used = window.used_percent.clamp(0.0, 100.0);
    if show_as_used { used } else { 100.0 - used }
}

#[cfg(test)]
#[path = "tray_presentation_tests.rs"]
pub(crate) mod tests;
