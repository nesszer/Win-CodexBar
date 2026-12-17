//! Data model for the GPUI tray panel: reads bridge-shaped
//! `ProviderUsageSnapshot` seeds and ports the row presentation rules of
//! `apps/desktop-tauri/src/lib/metricRowModel.ts` (English strings only).

use serde_json::Value;

pub const SESSION_MINUTES: f64 = 300.0;
pub const WEEK_MINUTES: f64 = 7.0 * 24.0 * 60.0;
/// Default quota warning thresholds (used %): high and critical.
const WARNING_USED: [f64; 2] = [70.0, 90.0];

#[derive(Clone, Debug)]
pub struct Pace {
    pub stage: String,
    pub delta: f64,
    pub expected: f64,
    pub actual: f64,
    pub eta: Option<f64>,
    pub will_last: bool,
    pub reset_window: bool,
}

#[derive(Clone, Debug)]
pub struct RateWindow {
    pub used: f64,
    pub remaining: f64,
    pub minutes: Option<f64>,
    pub reset: Option<String>,
    /// Absolute reset time; the tray recomputes pace from it at draw time.
    pub resets_at: Option<chrono::DateTime<chrono::Utc>>,
    pub regenerates: bool,
    pub hidden: bool,
    pub informational: bool,
    pub exhausted: bool,
    /// The extraRateWindows id, for extra lanes (claude-weekly-scoped-*).
    pub extra_id: Option<String>,
    pub pace: Option<Pace>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lane {
    Primary,
    Secondary,
    Tertiary,
    Extra,
}

#[derive(Clone, Debug)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub plan: Option<String>,
    pub email: Option<String>,
    pub updated_at: Option<f64>,
    pub error: Option<String>,
    /// The fetch allows pace (bridge `paceAuthoritative`, default true).
    pub pace_authoritative: bool,
    pub windows: Vec<(String, RateWindow, Lane)>,
}

#[derive(Clone, Debug)]
pub struct Spend {
    pub period: String,
    pub total: Option<f64>,
    pub included: usize,
    pub considered: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub percent_text: String,
    pub reset_text: Option<String>,
    pub meta_text: Option<String>,
    pub fill: f64,
    pub pace_percent: Option<f64>,
    pub pace_deficit: bool,
    pub markers: Vec<f64>,
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}
fn string(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn rate_window(v: &Value) -> Option<RateWindow> {
    if !v.is_object() {
        return None;
    }
    let used = num(v, "usedPercent").unwrap_or(0.0);
    let pace = v.get("pace").filter(|p| p.is_object()).map(|p| Pace {
        stage: string(p, "stage").unwrap_or_else(|| "on_track".into()),
        delta: num(p, "deltaPercent").unwrap_or(0.0),
        expected: num(p, "expectedUsedPercent").unwrap_or(f64::NAN),
        actual: num(p, "actualUsedPercent").unwrap_or(f64::NAN),
        eta: num(p, "etaSeconds"),
        will_last: flag(p, "willLastToReset"),
        reset_window: flag(p, "resetWindow"),
    });
    Some(RateWindow {
        used,
        remaining: num(v, "remainingPercent").unwrap_or(100.0),
        minutes: num(v, "windowMinutes"),
        reset: string(v, "resetDescription"),
        resets_at: string(v, "resetsAt")
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
            .map(|d| d.with_timezone(&chrono::Utc)),
        regenerates: flag(v, "resetRegenerates"),
        hidden: flag(v, "hiddenOnCard"),
        informational: flag(v, "isInformational"),
        exhausted: flag(v, "isExhausted"),
        extra_id: None,
        pace,
    })
}

fn fallback_label(minutes: Option<f64>, default: &str) -> String {
    match minutes {
        Some(m) if m == SESSION_MINUTES => "Session".into(),
        Some(m) if m == WEEK_MINUTES => "Weekly".into(),
        Some(m) if m == 1440.0 => "Daily".into(),
        _ => default.into(),
    }
}

pub fn provider_from_value(v: &Value) -> Option<Provider> {
    let id = string(v, "providerId")?;
    let mut windows = Vec::new();
    if let Some(w) = v.get("primary").and_then(rate_window) {
        let label =
            string(v, "primaryLabel").unwrap_or_else(|| fallback_label(w.minutes, "Primary"));
        windows.push((label, w, Lane::Primary));
    }
    if let Some(w) = v.get("secondary").and_then(rate_window) {
        let label =
            string(v, "secondaryLabel").unwrap_or_else(|| fallback_label(w.minutes, "Secondary"));
        windows.push((label, w, Lane::Secondary));
    }
    if let Some(w) = v.get("modelSpecific").and_then(rate_window) {
        windows.push(("Model-specific".into(), w, Lane::Tertiary));
    }
    if let Some(w) = v.get("tertiary").and_then(rate_window) {
        let label = string(v, "tertiaryLabel").unwrap_or_else(|| "Tertiary".into());
        windows.push((label, w, Lane::Tertiary));
    }
    if let Some(extras) = v.get("extraRateWindows").and_then(Value::as_array) {
        for e in extras {
            if let Some(mut w) = e.get("window").and_then(rate_window) {
                w.extra_id = string(e, "id");
                let label =
                    string(e, "title").unwrap_or_else(|| fallback_label(w.minutes, "Extra"));
                windows.push((label, w, Lane::Extra));
            }
        }
    }
    windows.retain(|(_, w, _)| !w.hidden);
    Some(Provider {
        name: string(v, "displayName").unwrap_or_else(|| id.clone()),
        id,
        plan: string(v, "planName"),
        email: string(v, "accountEmail").or_else(|| string(v, "accountLabel")),
        updated_at: string(v, "updatedAt").and_then(|s| parse_rfc3339(&s)),
        error: string(v, "error"),
        pace_authoritative: v
            .get("paceAuthoritative")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        windows,
    })
}

/// Seed file: one snapshot object or an array of them.
pub fn load_providers_from(raw: &str) -> Vec<Provider> {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    match value {
        Value::Array(items) => items.iter().filter_map(provider_from_value).collect(),
        other => provider_from_value(&other).into_iter().collect(),
    }
}

/// Spend seed: `{ "period": "30d", "rows": [{ "periodCost": 0.0 }, { "periodCost": null }] }`.
pub fn load_spend_from(raw: &str) -> Option<Spend> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let rows = v.get("rows")?.as_array()?;
    let costs: Vec<f64> = rows.iter().filter_map(|r| num(r, "periodCost")).collect();
    Some(Spend {
        period: string(&v, "period").unwrap_or_else(|| "30d".into()),
        total: if costs.is_empty() {
            None
        } else {
            Some(costs.iter().sum())
        },
        included: costs.len(),
        considered: rows.len(),
    })
}

/// Seconds since the Unix epoch for `YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)`.
pub fn parse_rfc3339(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, se) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let mut rest = &s[19..];
    let mut frac = 0.0;
    if let Some(r) = rest.strip_prefix('.') {
        let end = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
        frac = format!("0.{}", &r[..end]).parse().unwrap_or(0.0);
        rest = &r[end..];
    }
    let offset = match rest {
        "Z" | "z" | "" => 0,
        o if o.len() == 6 => {
            let sign = if o.starts_with('-') { -1 } else { 1 };
            sign * (o[1..3].parse::<i64>().ok()? * 3600 + o[4..6].parse::<i64>().ok()? * 60)
        }
        _ => return None,
    };
    // days_from_civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days * 86400 + h * 3600 + mi * 60 + se - offset) as f64 + frac)
}

pub fn relative_updated(updated: Option<f64>, now: f64) -> String {
    let Some(t) = updated else {
        return "Never updated".into();
    };
    let secs = (now - t).max(0.0).floor() as i64;
    let unit = |n: i64, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one} ago")
        } else {
            format!("{n} {many} ago")
        }
    };
    match secs {
        s if s < 60 => "Just now".into(),
        s if s < 3600 => unit(s / 60, "minute", "minutes"),
        s if s < 86400 => unit(s / 3600, "hour", "hours"),
        s => unit(s / 86400, "day", "days"),
    }
}

fn round_half_even(v: f64) -> f64 {
    let r = v.round();
    if (v % 1.0).abs() == 0.5 && r % 2.0 != 0.0 {
        r - 1.0
    } else {
        r
    }
}

pub fn countdown(seconds: f64) -> Option<String> {
    if seconds < 1.0 {
        return None;
    }
    let total = (seconds / 60.0).ceil().max(1.0) as i64;
    let (days, hours, minutes) = (total / 1440, (total / 60) % 24, total % 60);
    Some(if days > 0 {
        if hours > 0 {
            format!("{days}d {hours}h")
        } else if minutes > 0 {
            format!("{days}d {minutes}m")
        } else {
            format!("{days}d")
        }
    } else if hours > 0 {
        if minutes > 0 {
            format!("{hours}h {minutes}m")
        } else {
            format!("{hours}h")
        }
    } else {
        format!("{minutes}m")
    })
}

#[derive(PartialEq)]
enum PaceKind {
    Session,
    Weekly,
}

fn pace_kind(lane: Lane, minutes: Option<f64>, reset_window: bool) -> Option<PaceKind> {
    if reset_window && lane != Lane::Extra {
        return Some(PaceKind::Weekly);
    }
    let m = minutes?;
    match lane {
        Lane::Tertiary => None,
        Lane::Extra if m == SESSION_MINUTES => Some(PaceKind::Session),
        Lane::Extra if m == WEEK_MINUTES => Some(PaceKind::Weekly),
        Lane::Extra => None,
        _ if m <= SESSION_MINUTES => Some(PaceKind::Session),
        _ => Some(PaceKind::Weekly),
    }
}

/// `"onPace" | "deficit" | "reserve"` as in `PACE_DIRECTION`.
fn pace_direction(stage: &str) -> &'static str {
    match stage {
        "slightly_ahead" | "ahead" | "far_ahead" => "deficit",
        "slightly_behind" | "behind" | "far_behind" => "reserve",
        _ => "onPace",
    }
}

pub fn row(label: &str, w: &RateWindow, lane: Lane) -> Row {
    let used = if w.used.is_finite() {
        w.used.max(0.0)
    } else {
        0.0
    };
    let shown = (100.0 - used).clamp(0.0, 100.0);
    let percent_text = if shown > 0.0 && shown < 1.0 {
        "<1% left".to_string()
    } else {
        format!("{}% left", round_half_even(shown))
    };

    let visible = w
        .pace
        .as_ref()
        .filter(|_| used < 100.0 && !w.regenerates)
        .and_then(|p| {
            if !p.expected.is_finite() || !p.actual.is_finite() {
                return None;
            }
            let kind = pace_kind(lane, w.minutes, p.reset_window)?;
            let enough = p.expected >= 3.0;
            let hidden = match kind {
                PaceKind::Session => !enough,
                PaceKind::Weekly => !enough && p.eta != Some(0.0),
            };
            (!hidden).then_some((p, kind))
        });

    let meta_text = visible.as_ref().map(|(p, kind)| {
        let delta = p.delta.abs().round();
        let dir = pace_direction(&p.stage);
        let left = if delta == 0.0 || dir == "onPace" {
            "On pace".to_string()
        } else if dir == "deficit" {
            format!("{delta}% in deficit")
        } else {
            format!("{delta}% in reserve")
        };
        let right = if p.will_last {
            Some("Lasts until reset".to_string())
        } else {
            p.eta.map(|eta| match (countdown(eta), kind) {
                (Some(d), PaceKind::Session) => format!("Projected empty in {d}"),
                (None, PaceKind::Session) => "Projected empty now".into(),
                (Some(d), PaceKind::Weekly) => format!("Runs out in {d}"),
                (None, PaceKind::Weekly) => "Runs out now".into(),
            })
        };
        match right {
            Some(r) => format!("{left} · {r}"),
            None => left,
        }
    });

    let markers = match lane {
        Lane::Extra => Vec::new(),
        _ => {
            let mut m: Vec<f64> = WARNING_USED.iter().map(|u| 100.0 - u).collect();
            m.sort_by(f64::total_cmp);
            m
        }
    };
    let fill = match shown.round() {
        s if s <= 0.0 => 0.0,
        s if s >= 100.0 => 100.0,
        _ => shown,
    };
    let (pace_percent, pace_deficit) = match &visible {
        Some((p, _)) => (
            (pace_direction(&p.stage) != "onPace").then(|| (100.0 - p.expected).clamp(0.0, 100.0)),
            p.actual > p.expected,
        ),
        None => (None, false),
    };
    Row {
        label: label.to_string(),
        percent_text,
        reset_text: w.reset.clone(),
        meta_text,
        fill,
        pace_percent,
        pace_deficit,
        markers,
    }
}

/// `switcherWeeklyPercent`: the most-used weekly lane (else primary), as remaining %.
pub fn switcher_percent(p: &Provider) -> f64 {
    let lanes = p
        .windows
        .iter()
        .filter(|(_, _, l)| matches!(l, Lane::Primary | Lane::Secondary));
    let weekly = lanes
        .clone()
        .filter(|(_, w, _)| w.minutes == Some(WEEK_MINUTES))
        .max_by(|a, b| a.1.used.total_cmp(&b.1.used));
    weekly
        .or_else(|| lanes.clone().next())
        .map(|(_, w, _)| w.remaining.clamp(0.0, 100.0))
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(used: f64, minutes: f64, pace: Option<Pace>) -> RateWindow {
        RateWindow {
            used,
            remaining: 100.0 - used,
            minutes: Some(minutes),
            reset: Some("Resets in 2h 10m".into()),
            resets_at: None,
            regenerates: false,
            hidden: false,
            informational: false,
            exhausted: false,
            extra_id: None,
            pace,
        }
    }
    fn pace(stage: &str, d: f64, e: f64, a: f64, eta: Option<f64>, last: bool) -> Pace {
        Pace {
            stage: stage.into(),
            delta: d,
            expected: e,
            actual: a,
            eta,
            will_last: last,
            reset_window: false,
        }
    }

    // Expected strings and positions are the Tauri panel's (tauri-dom.json, seed3.json).
    #[test]
    fn rows_match_tauri_reference() {
        let r = row(
            "Session",
            &w(
                34.0,
                300.0,
                Some(pace("slightly_ahead", 6.0, 28.0, 34.0, None, true)),
            ),
            Lane::Primary,
        );
        assert_eq!(r.percent_text, "66% left");
        assert_eq!(
            r.meta_text.as_deref(),
            Some("6% in deficit · Lasts until reset")
        );
        assert_eq!(r.pace_percent, Some(72.0));
        assert!(r.pace_deficit);
        assert_eq!(r.markers, vec![10.0, 30.0]);

        let r = row(
            "Weekly",
            &w(
                61.0,
                WEEK_MINUTES,
                Some(pace("behind", -9.0, 70.0, 61.0, None, true)),
            ),
            Lane::Secondary,
        );
        assert_eq!(
            r.meta_text.as_deref(),
            Some("9% in reserve · Lasts until reset")
        );
        assert_eq!(r.pace_percent, Some(30.0));
        assert!(!r.pace_deficit);

        let r = row(
            "Session",
            &w(
                82.0,
                300.0,
                Some(pace("far_ahead", 31.0, 51.0, 82.0, Some(2400.0), false)),
            ),
            Lane::Primary,
        );
        assert_eq!(
            r.meta_text.as_deref(),
            Some("31% in deficit · Projected empty in 40m")
        );

        let r = row(
            "Weekly",
            &w(
                45.0,
                WEEK_MINUTES,
                Some(pace("on_track", 1.0, 44.0, 45.0, None, true)),
            ),
            Lane::Secondary,
        );
        assert_eq!(r.meta_text.as_deref(), Some("On pace · Lasts until reset"));
        assert_eq!(r.pace_percent, None);

        let r = row(
            "Model-specific",
            &w(12.0, WEEK_MINUTES, None),
            Lane::Tertiary,
        );
        assert_eq!(r.percent_text, "88% left");
        assert_eq!(r.meta_text, None);
    }

    #[test]
    fn relative_and_dates() {
        let t = parse_rfc3339("2026-12-17T08:00:00+00:00").unwrap();
        assert_eq!(t, 1_797_494_400.0);
        assert_eq!(parse_rfc3339("2026-12-17T09:00:00+01:00"), Some(t));
        assert_eq!(
            relative_updated(Some(t), t + 4.0 * 3600.0 + 59.0),
            "4 hours ago"
        );
        assert_eq!(relative_updated(Some(t), t + 61.0), "1 minute ago");
        assert_eq!(countdown(2400.0).as_deref(), Some("40m"));
        assert_eq!(countdown(90061.0).as_deref(), Some("1d 1h"));
    }
}
