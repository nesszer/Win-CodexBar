//! Float bar logic: parses the provider snapshots and picks what each pill shows.
//! No rune types here, so the parsing and the formatting can be tested on their own.

use std::cmp::Ordering;

use codexbar::core::ProviderId;
use codexbar::cost_reporting_period::CostReportingPeriod;
use codexbar::locale::{LocaleKey as K, format_locale, get_text};
use codexbar::settings::{Language, Settings};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lane {
    Primary,
    Secondary,
    Tertiary,
    Extra,
}

#[derive(Debug, Clone)]
pub struct RateWindow {
    pub lane: Lane,
    pub used: f64,
    pub minutes: Option<u32>,
    pub reset: Option<String>,
    pub informational: bool,
    pub exhausted: bool,
    pub hidden: bool,
    pub extra_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DailyCost {
    pub day: String,
    pub amount: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Cost {
    pub used: f64,
    pub currency_code: String,
    pub period: String,
    pub daily: Vec<DailyCost>,
}

#[derive(Debug, Clone)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub windows: Vec<RateWindow>,
    pub has_error: bool,
    pub cost: Option<Cost>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tone {
    Ok,
    Warn,
    Crit,
}

#[derive(Debug, Clone)]
pub struct Segment {
    pub label: String,
    pub reset: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Pill {
    pub id: String,
    pub name: String,
    pub tone: Tone,
    pub segments: Vec<Segment>,
}

#[derive(Debug, Clone)]
pub struct CostPill {
    pub id: String,
    pub name: String,
    pub items: Vec<String>,
    pub estimate: String,
}

pub fn parse_providers(values: &[Value]) -> Vec<Provider> {
    values.iter().filter_map(parse_provider).collect()
}

fn parse_provider(value: &Value) -> Option<Provider> {
    let id = value.get("providerId")?.as_str()?.to_string();
    let name = text_field(value, "displayName").unwrap_or_else(|| id.clone());
    let has_error = value
        .get("error")
        .and_then(Value::as_str)
        .is_some_and(|error| !error.trim().is_empty());
    let mut windows = Vec::new();
    for (key, lane) in [("primary", Lane::Primary), ("secondary", Lane::Secondary)] {
        if let Some(window) = window_value(value, key) {
            windows.push(parse_window(window, lane, None));
        }
    }
    let tertiary = window_value(value, "tertiary").or_else(|| window_value(value, "modelSpecific"));
    if let Some(window) = tertiary {
        windows.push(parse_window(window, Lane::Tertiary, None));
    }
    if let Some(extras) = value.get("extraRateWindows").and_then(Value::as_array) {
        for extra in extras {
            if let Some(window) = window_value(extra, "window") {
                let extra_id = text_field(extra, "id");
                windows.push(parse_window(window, Lane::Extra, extra_id));
            }
        }
    }
    let cost = window_value(value, "cost").and_then(parse_cost);
    Some(Provider {
        id,
        name,
        windows,
        has_error,
        cost,
    })
}

fn window_value<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.get(key).filter(|v| !v.is_null())
}

fn parse_window(value: &Value, lane: Lane, extra_id: Option<String>) -> RateWindow {
    RateWindow {
        lane,
        used: value
            .get("usedPercent")
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
        minutes: value
            .get("windowMinutes")
            .and_then(Value::as_u64)
            .and_then(|m| u32::try_from(m).ok()),
        reset: text_field(value, "resetDescription"),
        informational: flag(value, "isInformational"),
        exhausted: flag(value, "isExhausted"),
        hidden: flag(value, "hiddenOnCard"),
        extra_id,
    }
}

fn parse_cost(value: &Value) -> Option<Cost> {
    Some(Cost {
        used: value.get("used")?.as_f64()?,
        currency_code: text_field(value, "currencyCode").unwrap_or_else(|| "USD".to_string()),
        period: text_field(value, "period").unwrap_or_else(|| "month".to_string()),
        daily: value
            .get("daily")
            .and_then(Value::as_array)
            .map(|days| days.iter().filter_map(parse_daily).collect())
            .unwrap_or_default(),
    })
}

fn parse_daily(value: &Value) -> Option<DailyCost> {
    Some(DailyCost {
        day: text_field(value, "day")?,
        amount: value.get("amount").and_then(Value::as_f64),
    })
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn text_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Keeps the providers the bar shows, in the order it shows them.
pub fn visible(providers: Vec<Provider>, settings: &Settings) -> Vec<Provider> {
    let mut shown: Vec<Provider> = providers
        .into_iter()
        .filter(|p| {
            settings.enabled_providers.is_empty() || settings.enabled_providers.contains(&p.id)
        })
        .filter(|p| {
            settings.float_bar_provider_ids.is_empty()
                || settings.float_bar_provider_ids.contains(&p.id)
        })
        .collect();
    if settings.float_bar_use_provider_order {
        shown.sort_by_key(|p| {
            settings
                .provider_order
                .iter()
                .position(|id| *id == p.id)
                .unwrap_or(usize::MAX)
        });
    } else {
        shown.sort_by(|a, b| first_used(b).total_cmp(&first_used(a)));
    }
    shown
}

fn first_used(provider: &Provider) -> f64 {
    provider
        .windows
        .iter()
        .find(|w| !w.hidden)
        .map_or(-1.0, |w| w.used)
}

/// The windows one provider shows on its pill, each with the kind used for its thresholds.
pub fn metrics<'a>(
    provider: &'a Provider,
    settings: &Settings,
) -> Vec<(&'a RateWindow, &'static str)> {
    let shown: Vec<&RateWindow> = provider.windows.iter().filter(|w| !w.hidden).collect();
    if settings.float_bar_show_weekly {
        let session = shown
            .iter()
            .copied()
            .find(|w| w.lane == Lane::Primary && !w.informational && w.minutes == Some(300));
        let weekly = shown
            .iter()
            .copied()
            .find(|w| w.lane == Lane::Secondary && !w.informational && w.minutes == Some(10080));
        if let (Some(session), Some(weekly)) = (session, weekly) {
            let mut out = vec![(session, "session"), (weekly, "weekly")];
            let scoped = shown
                .iter()
                .copied()
                .filter(|w| {
                    w.lane == Lane::Extra
                        && !w.informational
                        && w.minutes == Some(10080)
                        && w.extra_id
                            .as_deref()
                            .is_some_and(|id| id.starts_with("claude-weekly-scoped-"))
                })
                .max_by(|a, b| {
                    a.exhausted
                        .cmp(&b.exhausted)
                        .then(a.used.partial_cmp(&b.used).unwrap_or(Ordering::Equal))
                });
            if let Some(scoped) = scoped {
                out.push((scoped, "weekly"));
            }
            return out;
        }
    }
    shown
        .first()
        .map(|w| {
            (
                *w,
                if w.lane == Lane::Primary {
                    "session"
                } else {
                    "weekly"
                },
            )
        })
        .into_iter()
        .collect()
}

pub fn tone_for(window: &RateWindow, provider_id: &str, kind: &str, settings: &Settings) -> Tone {
    if window.informational {
        return Tone::Ok;
    }
    let (high, critical) = match ProviderId::from_cli_name(provider_id) {
        Some(id) => {
            let thresholds = settings.usage_thresholds(id, kind);
            (thresholds.high, thresholds.critical)
        }
        None => (70.0, 90.0),
    };
    let remaining = (100.0 - window.used).clamp(0.0, 100.0);
    if window.exhausted || remaining <= 100.0 - critical {
        Tone::Crit
    } else if remaining <= 100.0 - high {
        Tone::Warn
    } else {
        Tone::Ok
    }
}

pub fn inline_reset(window: &RateWindow) -> Option<String> {
    let reset = window.reset.as_deref()?;
    let short = reset
        .strip_prefix("Resets in ")
        .or_else(|| reset.strip_prefix("Resets "))
        .unwrap_or(reset)
        .trim();
    (!short.is_empty()).then(|| short.to_string())
}

pub fn label_for(window: &RateWindow, show_as_used: bool) -> String {
    if window.informational {
        return inline_reset(window).unwrap_or_else(|| "–".to_string());
    }
    let pct = if show_as_used {
        window.used
    } else {
        100.0 - window.used
    };
    format!("{}%", pct.clamp(0.0, 100.0).round())
}

pub fn pills(shown: &[Provider], settings: &Settings) -> Vec<Pill> {
    shown.iter().filter_map(|p| pill(p, settings)).collect()
}

fn pill(provider: &Provider, settings: &Settings) -> Option<Pill> {
    if provider.has_error {
        return Some(Pill {
            id: provider.id.clone(),
            name: provider.name.clone(),
            tone: Tone::Crit,
            segments: vec![Segment {
                label: "!".to_string(),
                reset: None,
            }],
        });
    }
    let picked = metrics(provider, settings);
    if picked.is_empty() {
        return None;
    }
    let tone = picked
        .iter()
        .map(|(w, kind)| tone_for(w, &provider.id, kind, settings))
        .max()
        .unwrap_or(Tone::Ok);
    let segments = picked
        .iter()
        .map(|(w, _)| Segment {
            label: label_for(w, settings.show_as_used),
            reset: if settings.float_bar_show_reset_inline {
                inline_reset(w)
            } else {
                None
            },
        })
        .collect();
    Some(Pill {
        id: provider.id.clone(),
        name: provider.name.clone(),
        tone,
        segments,
    })
}

pub fn cost_pills(
    shown: &[Provider],
    settings: &Settings,
    lang: Language,
    today: &str,
) -> Vec<CostPill> {
    if !settings.float_bar_show_cost {
        return Vec::new();
    }
    shown
        .iter()
        .filter_map(|provider| {
            let cost = provider.cost.as_ref()?;
            let mut items = Vec::new();
            if let Some(day) = cost.daily.iter().find(|d| d.day == today) {
                items.push(format!(
                    "{} {}",
                    get_text(lang, K::CostPeriodToday),
                    money(day.amount, &cost.currency_code)
                ));
            }
            items.push(format!(
                "{} {}",
                period_label(lang, &cost.period),
                money(Some(cost.used), &cost.currency_code)
            ));
            Some(CostPill {
                id: provider.id.clone(),
                name: provider.name.clone(),
                items,
                estimate: get_text(lang, K::OverviewSpendEstimate),
            })
        })
        .collect()
}

pub fn cost_tooltip(name: &str, items: &[String], estimate: &str) -> String {
    format!("{name}: {} ({estimate})", items.join(" / "))
}

pub fn pill_tooltip(pill: &Pill) -> String {
    let mut parts = vec![pill.name.clone()];
    for segment in &pill.segments {
        parts.push(segment.label.clone());
        if let Some(reset) = &segment.reset {
            parts.push(reset.clone());
        }
    }
    parts.join(", ")
}

pub fn period_label(lang: Language, raw: &str) -> String {
    if raw == "month" {
        return get_text(lang, K::CostPeriodThisMonth);
    }
    match CostReportingPeriod::parse(raw) {
        Some(CostReportingPeriod::Rolling(1)) => get_text(lang, K::CostPeriodToday),
        Some(CostReportingPeriod::MonthToDate) => get_text(lang, K::CostPeriodMonthToDate),
        Some(CostReportingPeriod::AllAvailable) => get_text(lang, K::CostPeriodAll),
        Some(CostReportingPeriod::Rolling(days)) => {
            let days = days.to_string();
            format_locale(lang, K::CostPeriodLastDays, &[days.as_str()])
        }
        None => raw.to_string(),
    }
}

pub fn money(value: Option<f64>, code: &str) -> String {
    let Some(v) = value.filter(|v| v.is_finite()) else {
        return "—".to_string();
    };
    let cents = (v.abs() * 100.0).round() as u64;
    let sign = if v < 0.0 && cents > 0 { "-" } else { "" };
    let body = format!("{}.{:02}", group(cents / 100), cents % 100);
    if code.is_empty() || code == "USD" {
        format!("{sign}${body}")
    } else {
        format!("{sign}{code} {body}")
    }
}

fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

pub fn parse_saved(raw: &str) -> Option<(f32, f32)> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let x = value.get("x")?.as_f64()?;
    let y = value.get("y")?.as_f64()?;
    (x.is_finite() && y.is_finite()).then_some((x as f32, y as f32))
}

/// True when the bar's centre sits on one of the displays (physical pixels).
pub fn usable_on(x: f32, y: f32, w: f32, h: f32, displays: &[(f32, f32, f32, f32)]) -> bool {
    if x < -10000.0 || y < -10000.0 {
        return false;
    }
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    displays
        .iter()
        .any(|&(dx, dy, dw, dh)| cx >= dx && cx < dx + dw && cy >= dy && cy < dy + dh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_tooltip_joins_items_with_name_and_estimate() {
        let items = ["Today $1.00".to_string(), "Month $2.00".to_string()];
        assert_eq!(
            cost_tooltip("Codex", &items, "estimate"),
            "Codex: Today $1.00 / Month $2.00 (estimate)"
        );
    }

    #[test]
    fn money_formats_usd_and_other_codes() {
        assert_eq!(money(Some(1234.5), "USD"), "$1,234.50");
        assert_eq!(money(Some(0.0), "USD"), "$0.00");
        assert_eq!(money(Some(-0.5), "USD"), "-$0.50");
        assert_eq!(money(Some(3.0), "EUR"), "EUR 3.00");
        assert_eq!(money(None, "USD"), "—");
        assert_eq!(money(Some(f64::NAN), "USD"), "—");
    }

    #[test]
    fn saved_position_parses_and_rejects_bad_input() {
        assert_eq!(parse_saved(r#"{"x": 10.5, "y": 20}"#), Some((10.5, 20.0)));
        assert_eq!(parse_saved("not json"), None);
        assert_eq!(parse_saved(r#"{"x": 1}"#), None);
    }

    #[test]
    fn saved_position_must_sit_on_a_display() {
        let displays = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1920.0, 1080.0)];
        assert!(usable_on(100.0, 100.0, 360.0, 36.0, &displays));
        assert!(usable_on(2500.0, 500.0, 360.0, 36.0, &displays));
        assert!(!usable_on(4000.0, 4000.0, 360.0, 36.0, &displays));
        assert!(!usable_on(-32000.0, -32000.0, 360.0, 36.0, &displays));
        assert!(!usable_on(100.0, 100.0, 360.0, 36.0, &[]));
    }

    #[test]
    fn group_inserts_thousands_separators() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1_234_567), "1,234,567");
    }
}
