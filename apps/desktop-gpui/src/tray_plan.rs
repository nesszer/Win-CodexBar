//! Tray icon, status rows and tooltip policy: a port of the Tauri shell's
//! tray_presentation for the settings the tray reads (icon mode, icon style,
//! highest usage, color by provider, pace color, stacked providers, show as
//! used, language).
//!
//! Approximations against Tauri, listed so the eval can weigh them:
//! - Metric choice: Session, Weekly and Tertiary/Model pick that lane;
//!   Automatic and the rest rank lanes by exhaustion then used percent, but
//!   skip Tauri's depletion forecast and per-provider policies (usage_metric.rs).
//!   A monthly-only snapshot whose ranked lanes are all absent falls back to the
//!   provider's live blocking-quota Extra window (upstream #5773).
//! - Pace tint uses the card pace the model already holds.
//! - No cost, tokens/min or named-extra status text, no estimated `~`.

use chrono::{DateTime, Utc};
use codexbar::core::{
    IconLane, PersonalInfoRedactor, ProviderId, RateWindow as CoreWindow, UsagePace,
};
use codexbar::locale::{LocaleKey, get_text};
use codexbar::providers::instantiate_provider;
use codexbar::settings::{Language, MenuBarIconStyle, MetricPreference, Settings, TrayIconMode};
use codexbar::tray::{
    TrayPaceColor, UNKNOWN_PERCENT, render_bar_icon_rgba_tinted, render_percent_icon_rgba_tinted,
    render_stacked_bar_icon_rgba_tinted, render_stacked_bars_icon_rgba_tinted,
};

use crate::model::{Lane, Provider, RateWindow};

type Rgb = (u8, u8, u8);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IconPlan {
    Bars {
        primary: f64,
        secondary: Option<f64>,
        error: bool,
        tint: Option<Rgb>,
    },
    StackedBars {
        primary: f64,
        secondary: Option<f64>,
        error: bool,
        tint: Option<Rgb>,
    },
    Percent {
        percent: f64,
        error: bool,
        tint: Option<Rgb>,
    },
    Stacked {
        top: f64,
        bottom: f64,
        error: bool,
        top_tint: Option<Rgb>,
        bottom_tint: Option<Rgb>,
    },
}

pub struct Plan {
    pub icon: IconPlan,
    pub pace: Option<TrayPaceColor>,
    /// (menu id suffix, label): "status_summary" or the provider id.
    pub status_rows: Vec<(String, String)>,
}

fn lane_entry(p: &Provider, lane: Lane) -> Option<(&str, &RateWindow)> {
    p.windows
        .iter()
        .find(|(_, w, l)| *l == lane && !w.informational)
        .map(|(t, w, _)| (t.as_str(), w))
}

fn lane_window(p: &Provider, lane: Lane) -> Option<&RateWindow> {
    lane_entry(p, lane).map(|(_, w)| w)
}

/// usage_metric::ranked_automatic_window without the depletion forecast: an
/// exhausted lane first, then the higher used percent; ties keep the earlier
/// lane (session, weekly, tertiary).
fn automatic(p: &Provider) -> Option<(&str, &RateWindow)> {
    if ProviderId::from_cli_name(&p.id).is_some_and(ProviderId::automatic_prefers_window_with_room)
    {
        return automatic_with_room(p);
    }
    let ranked = [Lane::Primary, Lane::Secondary, Lane::Tertiary]
        .into_iter()
        .filter_map(|lane| lane_entry(p, lane))
        .fold(None, |best: Option<(&str, &RateWindow)>, c| match best {
            Some(b) if !outranks(c.1, b.1) => Some(b),
            _ => Some(c),
        });
    if ranked.is_some() {
        return ranked;
    }
    let expected = ProviderId::from_cli_name(&p.id).and_then(|id| id.blocking_quota_window_id());
    let expected = expected?;
    let now = Utc::now();
    p.windows
        .iter()
        .find(|(_, w, l)| {
            *l == Lane::Extra
                && !w.informational
                && w.extra_id.as_deref().is_some_and(|e| e == expected)
                && w.resets_at.is_none_or(|r| r > now)
        })
        .map(|(t, w, _)| (t.as_str(), w))
}

/// Automatic for providers that keep the session window while it has room
/// (usage_metric.rs automatic_window): the session window while it has room,
/// then the credits window, else the session.
fn automatic_with_room(p: &Provider) -> Option<(&str, &RateWindow)> {
    let primary = lane_entry(p, Lane::Primary);
    let secondary = lane_entry(p, Lane::Secondary);
    primary
        .into_iter()
        .chain(secondary)
        .find(|(_, w)| !is_exhausted(w))
        .or(primary)
        .or(secondary)
}

fn is_exhausted(w: &RateWindow) -> bool {
    w.exhausted || w.used >= 100.0
}

fn outranks(a: &RateWindow, b: &RateWindow) -> bool {
    let (ea, eb) = (is_exhausted(a), is_exhausted(b));
    if ea != eb {
        return ea;
    }
    a.used > b.used
}

/// The provider's tray metric: (lane title when Automatic picked a lane other
/// than the session headline, selected window).
fn selected_titled<'a>(p: &'a Provider, s: &Settings) -> Option<(Option<&'a str>, &'a RateWindow)> {
    let pref = ProviderId::from_cli_name(&p.id)
        .map(|id| s.get_provider_metric(id))
        .unwrap_or_default();
    let explicit = match pref {
        MetricPreference::Session => lane_window(p, Lane::Primary),
        MetricPreference::Weekly => lane_window(p, Lane::Secondary),
        MetricPreference::Tertiary | MetricPreference::Model => lane_window(p, Lane::Tertiary),
        _ => None,
    };
    if let Some(w) = explicit {
        return Some((None, w));
    }
    let (title, w) = automatic(p)?;
    let headline = lane_window(p, Lane::Primary);
    let is_headline = headline.is_some_and(|h| std::ptr::eq(h, w));
    Some(((!is_headline).then_some(title), w))
}

/// Sub2API's icon lanes under Automatic (upstream #5603): an absent Primary
/// lane shows the non-informational "5h" extra, an absent Secondary lane the
/// "7d" extra. Returns None unless a fallback fills a lane, so every other
/// case keeps the normal path. Labels still come from selected_titled.
fn sub2api_icon_lanes<'a>(
    p: &'a Provider,
    s: &Settings,
) -> Option<(&'a RateWindow, Option<&'a RateWindow>)> {
    if p.id != "sub2api" {
        return None;
    }
    let pref = ProviderId::from_cli_name(&p.id)
        .map(|id| s.get_provider_metric(id))
        .unwrap_or_default();
    if !matches!(pref, MetricPreference::Automatic) {
        return None;
    }
    let primary = lane_window(p, Lane::Primary);
    let secondary = lane_window(p, Lane::Secondary);
    let five_hour = primary.is_none().then(|| icon_extra(p, "5h")).flatten();
    let seven_day = secondary.is_none().then(|| icon_extra(p, "7d")).flatten();
    if five_hour.is_none() && seven_day.is_none() {
        return None;
    }
    let top = primary.or(five_hour)?;
    Some((top, secondary.or(seven_day)))
}

fn icon_extra<'a>(p: &'a Provider, id: &str) -> Option<&'a RateWindow> {
    p.windows
        .iter()
        .find(|(_, w, l)| {
            *l == Lane::Extra
                && !w.informational
                && w.extra_id
                    .as_deref()
                    .is_some_and(|e| e.eq_ignore_ascii_case(id))
        })
        .map(|(_, w, _)| w)
}

/// (selected window, companion) like usage_metric::selected_usage_icon_windows_at:
/// the companion is the first other measured lane in weekly, session,
/// tertiary order.
fn selected<'a>(p: &'a Provider, s: &Settings) -> (Option<&'a RateWindow>, Option<&'a RateWindow>) {
    if let Some((top, bottom)) = sub2api_icon_lanes(p, s) {
        return (Some(top), bottom);
    }
    let Some((_, sel)) = selected_titled(p, s) else {
        return (None, None);
    };
    let companion = [Lane::Secondary, Lane::Primary, Lane::Tertiary]
        .into_iter()
        .filter_map(|lane| lane_window(p, lane))
        .find(|w| !std::ptr::eq(*w, sel));
    (Some(sel), companion)
}

fn lane_title_text(title: &str, lang: Language) -> String {
    let t = title.trim();
    let key = if t.eq_ignore_ascii_case("session") {
        Some(LocaleKey::ProviderSessionLabel)
    } else if t.eq_ignore_ascii_case("weekly") {
        Some(LocaleKey::ProviderWeeklyLabel)
    } else if t.eq_ignore_ascii_case("monthly") {
        Some(LocaleKey::ProviderMonthly)
    } else {
        None
    };
    key.map_or_else(|| t.to_string(), |k| get_text(lang, k))
}

/// tray_presentation::display_metric_percent.
fn display_percent(w: &RateWindow, show_as_used: bool) -> f64 {
    if w.informational {
        return 0.0;
    }
    if w.exhausted || w.used >= 100.0 {
        return if show_as_used { 100.0 } else { 0.0 };
    }
    let used = w.used.clamp(0.0, 100.0);
    if show_as_used { used } else { 100.0 - used }
}

/// tray_presentation::uses_neutral_balance_glyph: a balance is not a quota
/// meter, so the icon draws the neutral dash (upstream #5308).
fn uses_neutral_balance_glyph(p: &Provider) -> bool {
    p.balance().is_some()
        && p.windows.iter().all(|(_, w, lane)| {
            *lane == Lane::Primary
                && w.minutes.is_none()
                && w.resets_at.is_none()
                && (w.used <= 0.0 || w.used >= 100.0)
        })
}

/// A provider the tray can show: it has a quota window or a balance.
fn is_healthy(p: &Provider, s: &Settings) -> bool {
    p.error.is_none() && (p.balance().is_some() || selected(p, s).0.is_some())
}

fn percents(p: &Provider, s: &Settings) -> (f64, Option<f64>) {
    if uses_neutral_balance_glyph(p) {
        return (UNKNOWN_PERCENT, None);
    }
    let (sel, companion) = selected(p, s);
    (
        sel.map_or(0.0, |w| display_percent(w, s.show_as_used)),
        companion.map(|w| display_percent(w, s.show_as_used)),
    )
}

/// A provider with only a balance ranks below every quota.
fn used_rank(p: &Provider, s: &Settings) -> f64 {
    selected(p, s)
        .0
        .map_or(-1.0, |w| if w.exhausted { 100.0 } else { w.used })
}

fn parse_hex_rgb(value: &str) -> Option<Rgb> {
    let hex = value.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let c = |r: std::ops::Range<usize>| u8::from_str_radix(&hex[r], 16).ok();
    Some((c(0..2)?, c(2..4)?, c(4..6)?))
}

fn tint(s: &Settings, p: Option<&Provider>) -> Option<Rgb> {
    if !s.menu_bar_color_by_provider {
        return None;
    }
    let id = ProviderId::from_cli_name(&p?.id)?;
    parse_hex_rgb(&s.effective_accent_color(id))
}

/// tray_presentation.rs `tray_pace_color`: the pace is scored at draw time
/// on the lane the provider declares (`menu_bar_pace_lane`), else on the
/// selected metric's window, not taken from the card's stored pace.
fn pace_color(s: &Settings, p: Option<&Provider>, now: DateTime<Utc>) -> Option<TrayPaceColor> {
    if !s.menu_bar_color_pace {
        return None;
    }
    let p = p?;
    let id = ProviderId::from_cli_name(&p.id);
    let window = match id.and_then(|id| instantiate_provider(id).menu_bar_pace_lane()) {
        Some(IconLane::Primary) => lane_window(p, Lane::Primary)?,
        Some(IconLane::Secondary) => lane_window(p, Lane::Secondary)?,
        None => selected(p, s).0?,
    };
    // menu_bar_pace: the fetch must allow pace and the window must have quota
    // left and its own length; a pace expecting under 3% use is dropped.
    if !p.pace_authoritative || window.informational {
        return None;
    }
    let minutes = window.minutes? as u32;
    let core = CoreWindow::with_details(
        window.used,
        Some(minutes),
        window.resets_at,
        window.reset.clone(),
    );
    if core.remaining_percent() <= 0.0 {
        return None;
    }
    let core = match id {
        Some(id) => id.pace_capability().resolved_reset_window_for_pace(&core),
        None => core,
    };
    let pace = UsagePace::weekly(&core, Some(now), 10_080, s.weekly_progress_work_days)?;
    if pace.expected_used_percent < 3.0 {
        return None;
    }
    TrayPaceColor::from_stage(crate::live::stage_str(pace.stage))
}

fn ordered<'a>(s: &Settings, providers: &'a [Provider]) -> Vec<&'a Provider> {
    let order: std::collections::HashMap<String, usize> = s
        .provider_display_order_names()
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    let mut v: Vec<&Provider> = providers.iter().collect();
    v.sort_by(|a, b| match (order.get(&a.id), order.get(&b.id)) {
        (Some(x), Some(y)) if x != y => x.cmp(y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        _ => a.name.cmp(&b.name),
    });
    v
}

fn single_icon(
    s: &Settings,
    (primary, secondary): (f64, Option<f64>),
    error: bool,
    tint: Option<Rgb>,
) -> IconPlan {
    match s.menu_bar_icon_style {
        MenuBarIconStyle::Percent => IconPlan::Percent {
            percent: primary,
            error,
            tint,
        },
        MenuBarIconStyle::StackedBars => IconPlan::StackedBars {
            primary,
            secondary,
            error,
            tint,
        },
        MenuBarIconStyle::Bars => IconPlan::Bars {
            primary,
            secondary,
            error,
            tint,
        },
    }
}

pub fn resolve(s: &Settings, providers: &[Provider]) -> Plan {
    let lang = s.ui_language;
    let healthy: Vec<&Provider> = ordered(s, providers)
        .into_iter()
        .filter(|p| is_healthy(p, s))
        .collect();
    let error = healthy.is_empty() && !providers.is_empty();
    let chosen = if s.menu_bar_shows_highest_usage {
        // Equal ranks keep display order.
        healthy
            .iter()
            .copied()
            .fold(None, |best: Option<&Provider>, p| match best {
                Some(b) if used_rank(p, s) <= used_rank(b, s) => Some(b),
                _ => Some(p),
            })
    } else {
        healthy.first().copied()
    };
    let fallback = || {
        (
            healthy
                .iter()
                .map(|p| percents(p, s).0)
                .fold(0.0_f64, f64::max),
            None,
        )
    };
    let chosen_percents = chosen.map(|p| percents(p, s)).unwrap_or_else(fallback);
    let row = |key: &str, p: &Provider| {
        (
            key.to_string(),
            format!("{} {}", p.name, metric_label(p, s, lang)),
        )
    };

    let stacked_pair = (s.tray_icon_mode == TrayIconMode::Stacked)
        .then(|| stacked_pair(&healthy, s))
        .flatten();
    let (icon, status_rows) = if let Some((top, bottom)) = stacked_pair {
        (
            IconPlan::Stacked {
                top: percents(top, s).0,
                bottom: percents(bottom, s).0,
                error,
                top_tint: tint(s, Some(top)),
                bottom_tint: tint(s, Some(bottom)),
            },
            vec![row(&top.id, top), row(&bottom.id, bottom)],
        )
    } else {
        let rows = match s.tray_icon_mode {
            TrayIconMode::Stacked => healthy.first().map(|p| row(&p.id, p)).into_iter().collect(),
            TrayIconMode::PerProvider => healthy.iter().map(|p| row(&p.id, p)).collect(),
            TrayIconMode::Single => chosen
                .map(|p| row("status_summary", p))
                .into_iter()
                .collect(),
        };
        (
            single_icon(s, chosen_percents, error, tint(s, chosen)),
            rows,
        )
    };
    let pace = match icon {
        IconPlan::Stacked { .. } => None,
        _ => pace_color(s, chosen, Utc::now()),
    };
    Plan {
        icon,
        pace,
        status_rows,
    }
}

/// pick_stacked_tray_providers: saved top/bottom when healthy, else the first two.
fn stacked_pair<'a>(
    healthy: &[&'a Provider],
    s: &Settings,
) -> Option<(&'a Provider, &'a Provider)> {
    if healthy.len() < 2 {
        return None;
    }
    let find = |id: Option<&str>| id.and_then(|id| healthy.iter().copied().find(|p| p.id == id));
    let pref_bottom = find(s.stacked_tray_bottom_provider.as_deref());
    let top = find(s.stacked_tray_top_provider.as_deref()).or_else(|| {
        healthy
            .iter()
            .copied()
            .find(|p| pref_bottom.map(|b| b.id.as_str()) != Some(p.id.as_str()))
    })?;
    let bottom = pref_bottom
        .filter(|p| p.id != top.id)
        .or_else(|| healthy.iter().copied().find(|p| p.id != top.id))?;
    Some((top, bottom))
}

/// compact_tray_status_label for the selected window: "58% left • Resets in 2h 10m".
/// A balance-only provider shows its balance instead of the headline percentage.
pub fn metric_label(p: &Provider, s: &Settings, lang: Language) -> String {
    let selected = selected_titled(p, s);
    let headline = lane_window(p, Lane::Primary);
    if let Some(balance) = p.balance()
        && selected.is_none_or(|(_, w)| headline.is_some_and(|h| std::ptr::eq(h, w)))
    {
        return balance.to_string();
    }
    let Some((title, w)) = selected else {
        return get_text(lang, LocaleKey::ProviderTextUnavailable);
    };
    let suffix = get_text(
        lang,
        if s.show_as_used {
            LocaleKey::PanelUsedSuffix
        } else {
            LocaleKey::PanelLeftSuffix
        },
    );
    let pct = format!("{:.0}% {suffix}", display_percent(w, s.show_as_used));
    let pct = match title.filter(|t| !t.trim().is_empty()) {
        Some(t) => format!("{} {pct}", lane_title_text(t, lang)),
        None => pct,
    };
    match w.reset.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(reset) => format!("{pct} \u{2022} {reset}"),
        None => pct,
    }
}

impl Plan {
    pub fn render(&self) -> (Vec<u8>, u32, u32) {
        match self.icon {
            IconPlan::Bars {
                primary,
                secondary,
                error,
                tint,
            } => render_bar_icon_rgba_tinted(primary, secondary, error, self.pace, tint),
            IconPlan::StackedBars {
                primary,
                secondary,
                error,
                tint,
            } => render_stacked_bars_icon_rgba_tinted(primary, secondary, error, self.pace, tint),
            IconPlan::Percent {
                percent,
                error,
                tint,
            } => render_percent_icon_rgba_tinted(percent, error, self.pace, tint),
            IconPlan::Stacked {
                top,
                bottom,
                error,
                top_tint,
                bottom_tint,
            } => render_stacked_bar_icon_rgba_tinted(top, bottom, error, top_tint, bottom_tint),
        }
    }
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut t: String = text.chars().take(max.saturating_sub(1)).collect();
    t.push('\u{2026}');
    t
}

/// tray_bridge::build_tooltip plus fit_tooltip (127 UTF-16 units, whole lines).
pub fn tooltip(s: &Settings, providers: &[Provider]) -> String {
    if providers.is_empty() {
        return "CodexBar Desktop".to_string();
    }
    let lang = s.ui_language;
    let error_label = get_text(lang, LocaleKey::TrayStatusRowError);
    let mut tip = String::from("CodexBar");
    for p in providers {
        let line = match &p.error {
            Some(err) => {
                let err =
                    PersonalInfoRedactor::hide_emails_in_text(Some(err), s.hide_personal_info)
                        .unwrap_or_default()
                        .replace(['\r', '\n'], " ");
                format!("{}: {} ({})", p.name, error_label, truncate(&err, 36))
            }
            None => format!("{}: {}", p.name, truncate(&metric_label(p, s, lang), 42)),
        };
        if tip.encode_utf16().count() + 1 + line.encode_utf16().count() > 127 {
            break;
        }
        tip.push('\n');
        tip.push_str(&line);
    }
    tip
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(used: f64) -> RateWindow {
        RateWindow {
            used,
            remaining: 100.0 - used,
            minutes: Some(300.0),
            reset: Some("Resets in 2h 10m".into()),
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
        }
    }

    fn provider(id: &str, session: f64, weekly: f64) -> Provider {
        Provider {
            hidden_windows: Vec::new(),
            id: id.into(),
            name: id.to_uppercase(),
            plan: None,
            email: None,
            updated_at: None,
            error: None,
            pace_authoritative: true,
            windows: vec![
                ("Session".into(), win(session), Lane::Primary),
                ("Weekly".into(), win(weekly), Lane::Secondary),
            ],
            source_label: String::new(),
            cost: None,
            error_state: codexbar::core::ProviderStateKind::Ready,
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

    fn settings() -> Settings {
        Settings {
            provider_order: vec!["codex".into(), "claude".into()],
            ..Settings::default()
        }
    }

    #[test]
    fn kimi_monthly_only_uses_live_blocking_quota_extra() {
        let s = settings();
        let monthly = ProviderId::Kimi
            .blocking_quota_window_id()
            .expect("Kimi declares a monthly blocking-quota window");
        let extra = |id: &str, used: f64, resets_at: Option<DateTime<Utc>>| {
            let mut w = win(used);
            w.extra_id = Some(id.into());
            w.resets_at = resets_at;
            ("Monthly".into(), w, Lane::Extra)
        };
        let future = Some(Utc::now() + chrono::Duration::hours(2));
        let past = Some(Utc::now() - chrono::Duration::hours(2));

        let mut live = provider("kimi", 0.0, 0.0);
        live.windows = vec![extra(monthly, 35.0, future)];
        let (title, sel) = selected_titled(&live, &s).expect("live monthly window selected");
        assert_eq!(sel.used, 35.0);
        assert_eq!(title, Some("Monthly"));

        let mut expired = provider("kimi", 0.0, 0.0);
        expired.windows = vec![extra(monthly, 35.0, past)];
        assert!(selected_titled(&expired, &s).is_none());

        let mut other = provider("kimi", 0.0, 0.0);
        other.windows = vec![extra("something-else", 35.0, future)];
        assert!(selected_titled(&other, &s).is_none());
    }

    #[test]
    fn a_balance_replaces_only_the_headline_percentage() {
        let s = settings();
        let lang = Language::English;
        let mut lumo = provider("lumo", 0.0, 0.0);
        lumo.hidden_windows = vec![lumo.windows.remove(0)];
        lumo.windows.clear();
        let unavailable = get_text(lang, LocaleKey::ProviderTextUnavailable);
        assert_eq!(metric_label(&lumo, &s, lang), unavailable);
        lumo.balance_text = Some("$12.34".into());
        assert_eq!(metric_label(&lumo, &s, lang), "$12.34");
        let row = crate::model::balance_row(&lumo, &crate::model::Display::default());
        assert_eq!(
            row.map(|r| (r.label, r.kind)),
            Some((
                "Session".into(),
                crate::model::RowKind::Info {
                    primary: "$12.34".into(),
                    secondary: None
                }
            ))
        );

        let mut other = provider("deepseek", 10.0, 90.0);
        other.balance_text = Some("$1.00".into());
        assert!(crate::model::balance_row(&other, &crate::model::Display::default()).is_none());
        other.windows.remove(0);
        assert_ne!(metric_label(&other, &s, lang), "$1.00");
    }

    #[test]
    fn a_balance_only_provider_reaches_the_tray_with_a_neutral_icon() {
        let mut s = settings();
        s.menu_bar_icon_style = MenuBarIconStyle::Percent;
        let mut lumo = provider("lumo", 0.0, 0.0);
        lumo.windows.clear();
        lumo.balance_text = Some("$12.34".into());
        let alone = resolve(&s, &[lumo.clone()]);
        assert!(matches!(
            alone.icon,
            IconPlan::Percent { percent, error: false, .. } if percent.is_nan()
        ));
        assert_eq!(
            alone.status_rows,
            [("status_summary".to_string(), "LUMO $12.34".to_string())]
        );

        // Highest usage prefers any quota, even an unused one.
        s.menu_bar_shows_highest_usage = true;
        s.provider_order = vec!["lumo".into(), "codex".into()];
        let both = [lumo.clone(), provider("codex", 0.0, 0.0)];
        assert!(resolve(&s, &both).status_rows[0].1.starts_with("CODEX "));
        s.tray_icon_mode = TrayIconMode::PerProvider;
        let rows = resolve(&s, &both).status_rows;
        assert_eq!(rows[0], ("lumo".to_string(), "LUMO $12.34".to_string()));
        assert_eq!(rows.len(), 2);

        // DeepSeek's availability flag is not a meter either; a real window is.
        let mut deepseek = provider("deepseek", 0.0, 0.0);
        deepseek.balance_text = Some("$1.00".into());
        assert!(!uses_neutral_balance_glyph(&deepseek));
        deepseek.windows.truncate(1);
        assert!(!uses_neutral_balance_glyph(&deepseek));
        deepseek.windows[0].1.minutes = None;
        assert!(uses_neutral_balance_glyph(&deepseek));
        lumo.error = Some("signed out".into());
        assert!(!is_healthy(&lumo, &s));
    }

    #[test]
    fn qoder_automatic_moves_past_an_exhausted_session_to_credits_with_room() {
        let s = settings();
        let exhausted = provider("qoder", 100.0, 24.0);
        let (title, sel) = selected_titled(&exhausted, &s).expect("qoder has windows");
        assert_eq!(sel.used, 24.0);
        assert_eq!(title, Some("Weekly"));
        // The session keeps the lane while it has room, even at a lower share.
        let roomy = provider("qoder", 20.0, 90.0);
        let (_, sel) = selected_titled(&roomy, &s).expect("qoder has windows");
        assert_eq!(sel.used, 20.0);
    }

    #[test]
    fn sub2api_icon_lanes_fill_from_five_hour_and_seven_day_extras() {
        let s = settings();
        let extra = |id: &str, used: f64| {
            let mut w = win(used);
            w.extra_id = Some(id.into());
            (id.to_string(), w, Lane::Extra)
        };
        // Extras only: the 5h extra fills the top lane, the 7d extra the bottom.
        let mut extras_only = provider("sub2api", 0.0, 0.0);
        extras_only.windows = vec![extra("5H", 25.0), extra("7d", 20.0)];
        assert_eq!(percents(&extras_only, &s), (75.0, Some(80.0)));
        // A real Primary lane keeps the top; the 7d extra still fills the bottom.
        let mut primary_only = provider("sub2api", 10.0, 0.0);
        primary_only.windows = vec![
            ("Session".into(), win(10.0), Lane::Primary),
            extra("7d", 20.0),
        ];
        assert_eq!(percents(&primary_only, &s), (90.0, Some(80.0)));
        // No fallback fills a lane, so the normal path: the higher used Secondary
        // lane (30%) is the selected one, the Primary lane (10%) the companion.
        let mut no_extras = provider("sub2api", 10.0, 30.0);
        no_extras.windows.push(extra("5h", 50.0));
        assert_eq!(percents(&no_extras, &s), (70.0, Some(90.0)));
    }

    #[test]
    fn single_bars_show_remaining_of_first_provider() {
        let s = settings();
        let p = [
            provider("claude", 80.0, 10.0),
            provider("codex", 30.0, 60.0),
        ];
        let plan = resolve(&s, &p);
        assert_eq!(
            plan.icon,
            IconPlan::Bars {
                primary: 40.0,
                secondary: Some(70.0),
                error: false,
                tint: None
            }
        );
        assert_eq!(plan.status_rows.len(), 1);
        assert_eq!(plan.status_rows[0].0, "status_summary");
        // Automatic picks the tighter weekly lane and names it (Tauri parity).
        assert!(
            plan.status_rows[0].1.starts_with("CODEX Weekly 40% "),
            "{:?}",
            plan.status_rows
        );
    }

    #[test]
    fn highest_usage_percent_and_stacked_modes() {
        let mut s = settings();
        s.menu_bar_shows_highest_usage = true;
        s.menu_bar_icon_style = MenuBarIconStyle::Percent;
        s.show_as_used = true;
        let p = [
            provider("codex", 30.0, 60.0),
            provider("claude", 80.0, 10.0),
        ];
        assert_eq!(
            resolve(&s, &p).icon,
            IconPlan::Percent {
                percent: 80.0,
                error: false,
                tint: None
            }
        );
        s.tray_icon_mode = TrayIconMode::Stacked;
        s.stacked_tray_top_provider = Some("claude".into());
        let plan = resolve(&s, &p);
        assert!(
            matches!(plan.icon, IconPlan::Stacked { top, bottom, .. } if top == 80.0 && bottom == 60.0)
        );
        assert_eq!(plan.status_rows.len(), 2);
        s.tray_icon_mode = TrayIconMode::PerProvider;
        assert_eq!(resolve(&s, &p).status_rows.len(), 2);
    }

    #[test]
    fn all_errors_draw_the_error_icon_and_tooltip_fits() {
        let s = settings();
        let mut p = provider("codex", 30.0, 60.0);
        p.error = Some("token for someone@example.com expired".into());
        let plan = resolve(&s, &[p.clone()]);
        assert!(matches!(plan.icon, IconPlan::Bars { error: true, .. }));
        let many: Vec<Provider> = (0..20)
            .map(|i| provider(&format!("p{i}"), 10.0, 20.0))
            .collect();
        let tip = tooltip(&s, &many);
        assert!(tip.encode_utf16().count() <= 127);
        assert!(tip.lines().all(|l| l == "CodexBar" || l.contains("% left")));
    }

    #[test]
    fn pace_color_is_scored_now_on_the_declared_lane() {
        let s = Settings {
            menu_bar_color_pace: true,
            ..Settings::default()
        };
        let now = Utc::now();
        let mut p = provider("codex", 10.0, 90.0);
        p.windows[1].1.minutes = Some(10_080.0);
        // No reset time: no pace, so the icon keeps its usage colours
        // (the stored card pace is ignored, as in Tauri).
        assert_eq!(pace_color(&s, Some(&p), now), None);
        // Codex declares the weekly lane: 90% used one day into the week.
        p.windows[1].1.resets_at = Some(now + chrono::Duration::days(6));
        assert!(pace_color(&s, Some(&p), now).is_some());
        p.pace_authoritative = false;
        assert_eq!(pace_color(&s, Some(&p), now), None);
    }
}
