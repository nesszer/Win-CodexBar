//! Usage model for the tray flyout: parses the usage snapshot JSON the shell hands over and
//! works out the rows, pace text and markers each card draws. Ported from the GPUI model
//! (apps/desktop-gpui/src/model.rs) for the parts the flyout shows.

use chrono::{DateTime, Utc};
use serde_json::Value;

pub const SESSION_MINUTES: f64 = 300.0;
pub const WEEK_MINUTES: f64 = 10080.0;
/// Warning thresholds in percent used; drawn as ticks on each bar.
pub const WARNING_USED: [f64; 2] = [70.0, 90.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Primary,
    Secondary,
    Tertiary,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Pace {
    pub stage: String,
    pub delta: f64,
    pub expected: f64,
    pub actual: f64,
    pub eta: Option<f64>,
    pub will_last: bool,
    pub reset_window: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RateWindow {
    pub used: f64,
    pub remaining: f64,
    pub minutes: Option<f64>,
    pub reset: Option<String>,
    pub resets_at: Option<DateTime<Utc>>,
    pub regenerates: bool,
    pub informational: bool,
    pub exhausted: bool,
    pub description_is_detail: bool,
    pub pace: Option<Pace>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub label: String,
    pub lane: Lane,
    pub rate: RateWindow,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub plan: Option<String>,
    pub email: Option<String>,
    pub updated_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    pub windows: Vec<Window>,
}

/// One metric line on a card, already in display text.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: String,
    pub percent_text: String,
    pub reset_text: Option<String>,
    pub meta_text: Option<String>,
    pub detail_text: Option<String>,
    pub exhausted: bool,
    /// Bar fill in percent of the window left, 0..=100.
    pub fill: f32,
    /// Pace marker position in percent left, when a pace line is shown.
    pub pace_percent: Option<f32>,
    pub pace_deficit: bool,
    /// Warning tick positions in percent left.
    pub markers: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spend {
    pub period: String,
    pub total: Option<f64>,
    pub included: usize,
    pub considered: usize,
}

impl Spend {
    /// "~$0.00" while some providers have no spend, "$0.00" once all do, "—" with no total.
    pub fn total_text(&self) -> String {
        match self.total {
            None => "—".to_string(),
            Some(total) if self.included < self.considered => format!("~${total:.2}"),
            Some(total) => format!("${total:.2}"),
        }
    }

    pub fn caption(&self) -> String {
        format!(
            "{} of {} providers have spend · local/provider estimates",
            self.included, self.considered
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaceKind {
    Session,
    Weekly,
}

enum Direction {
    Deficit,
    Reserve,
    OnPace,
}

pub fn providers_from_values(raw: &[Value]) -> Vec<Provider> {
    raw.iter().filter_map(provider_from_value).collect()
}

pub fn load_spend_from(raw: &str) -> Option<Spend> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let rows = v.get("rows")?.as_array()?;
    let costs: Vec<f64> = rows.iter().filter_map(|r| num(r, "periodCost")).collect();
    Some(Spend {
        period: string(&v, "period").unwrap_or_else(|| "30d".to_string()),
        total: (!costs.is_empty()).then(|| costs.iter().sum()),
        included: costs.len(),
        considered: rows.len(),
    })
}

/// "Just now", "N minutes ago", "N hours ago" or "N days ago" for the card subtitle.
pub fn relative_updated(updated: Option<DateTime<Utc>>, now: DateTime<Utc>) -> String {
    let Some(at) = updated else {
        return "Never updated".to_string();
    };
    let secs = (now - at).num_seconds().max(0);
    match secs {
        0..60 => "Just now".to_string(),
        60..3600 => ago(secs / 60, "minute"),
        3600..86400 => ago(secs / 3600, "hour"),
        _ => ago(secs / 86400, "day"),
    }
}

/// Short countdown such as "2h 10m", "40m" or "3d 5h"; None under one second.
pub fn countdown(seconds: f64) -> Option<String> {
    if seconds < 1.0 {
        return None;
    }
    let total = (seconds / 60.0).ceil() as i64;
    let (days, hours, mins) = (total / 1440, (total % 1440) / 60, total % 60);
    Some(match (days, hours, mins) {
        (0, 0, m) => format!("{m}m"),
        (0, h, 0) => format!("{h}h"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, 0, 0) => format!("{d}d"),
        (d, 0, m) => format!("{d}d {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    })
}

/// Percent left that drives a provider's tab-strip usage line: the weekly window with the most
/// used, else the first primary or secondary window.
pub fn switcher_percent(p: &Provider) -> f32 {
    let weekly = p
        .windows
        .iter()
        .filter(|w| w.rate.minutes == Some(WEEK_MINUTES))
        .max_by(|a, b| a.rate.used.total_cmp(&b.rate.used));
    let pick = weekly.or_else(|| {
        p.windows
            .iter()
            .find(|w| matches!(w.lane, Lane::Primary | Lane::Secondary))
    });
    pick.map_or(0.0, |w| w.rate.remaining.clamp(0.0, 100.0) as f32)
}

pub fn rows(p: &Provider, now: DateTime<Utc>) -> Vec<Row> {
    p.windows
        .iter()
        .filter(|w| !w.rate.informational)
        .map(|w| row(w, now))
        .collect()
}

fn row(w: &Window, now: DateTime<Utc>) -> Row {
    let rate = &w.rate;
    let shown = rate.remaining.clamp(0.0, 100.0);
    let percent_text = if shown > 0.0 && shown < 1.0 {
        "<1% left".to_string()
    } else {
        format!("{}% left", shown.round())
    };
    let meta_text = rate
        .pace
        .as_ref()
        .zip(pace_kind(w.lane, rate))
        .and_then(|(p, kind)| pace_line(p, kind));
    let (pace_percent, pace_deficit) = match (&meta_text, &rate.pace) {
        (Some(_), Some(p)) => (
            Some((100.0 - p.expected).clamp(0.0, 100.0) as f32),
            p.actual > p.expected,
        ),
        _ => (None, false),
    };
    Row {
        label: w.label.clone(),
        percent_text,
        reset_text: reset_text(rate, now),
        meta_text,
        detail_text: rate
            .description_is_detail
            .then(|| rate.reset.clone())
            .flatten(),
        exhausted: rate.exhausted,
        fill: shown as f32,
        pace_percent,
        pace_deficit,
        markers: WARNING_USED
            .iter()
            .rev()
            .map(|t| (100.0 - t) as f32)
            .collect(),
    }
}

fn reset_text(rate: &RateWindow, now: DateTime<Utc>) -> Option<String> {
    let Some(at) = rate.resets_at else {
        return if rate.description_is_detail {
            None
        } else {
            rate.reset.clone()
        };
    };
    let secs = (at - now).num_milliseconds() as f64 / 1000.0;
    Some(match (countdown(secs), rate.regenerates) {
        (Some(c), true) => format!("Regenerates in {c}"),
        (None, true) => "Regenerates now".to_string(),
        (Some(c), false) => format!("Resets in {c}"),
        (None, false) => "Resets now".to_string(),
    })
}

fn pace_kind(lane: Lane, rate: &RateWindow) -> Option<PaceKind> {
    let reset_window = rate.pace.as_ref().is_some_and(|p| p.reset_window);
    if reset_window {
        return Some(PaceKind::Weekly);
    }
    match lane {
        Lane::Tertiary => None,
        Lane::Primary | Lane::Secondary => {
            Some(if rate.minutes.unwrap_or(WEEK_MINUTES) <= SESSION_MINUTES {
                PaceKind::Session
            } else {
                PaceKind::Weekly
            })
        }
    }
}

/// "6% in deficit · Lasts until reset", or None when the pace is too small to show.
fn pace_line(p: &Pace, kind: PaceKind) -> Option<String> {
    let weekly = kind == PaceKind::Weekly;
    if p.expected < 3.0 && !(weekly && p.eta == Some(0.0)) {
        return None;
    }
    let delta = p.delta.abs().round();
    let left = match direction(&p.stage) {
        Direction::Deficit => format!("{delta}% in deficit"),
        Direction::Reserve => format!("{delta}% in reserve"),
        Direction::OnPace => "On pace".to_string(),
    };
    let right = if p.will_last {
        Some("Lasts until reset".to_string())
    } else {
        p.eta.and_then(countdown).map(|c| match kind {
            PaceKind::Session => format!("Projected empty in {c}"),
            PaceKind::Weekly => format!("Runs out in {c}"),
        })
    };
    Some(match right {
        Some(right) => format!("{left} · {right}"),
        None => left,
    })
}

fn direction(stage: &str) -> Direction {
    match stage {
        "slightly_ahead" | "ahead" | "far_ahead" => Direction::Deficit,
        "slightly_behind" | "behind" | "far_behind" => Direction::Reserve,
        _ => Direction::OnPace,
    }
}

fn provider_from_value(v: &Value) -> Option<Provider> {
    let id = string(v, "providerId")?;
    let mut windows = Vec::new();
    if let Some(rate) = v.get("primary").and_then(rate_window) {
        let label = string(v, "primaryLabel")
            .or_else(|| fallback_label(rate.minutes))
            .unwrap_or_else(|| "Primary".to_string());
        windows.push(Window {
            label,
            lane: Lane::Primary,
            rate,
        });
    }
    if let Some(rate) = v.get("secondary").and_then(rate_window) {
        let label = string(v, "secondaryLabel")
            .or_else(|| fallback_label(rate.minutes))
            .unwrap_or_else(|| "Secondary".to_string());
        windows.push(Window {
            label,
            lane: Lane::Secondary,
            rate,
        });
    }
    if let Some(rate) = v.get("modelSpecific").and_then(rate_window) {
        windows.push(Window {
            label: "Model-specific".to_string(),
            lane: Lane::Tertiary,
            rate,
        });
    }
    if let Some(rate) = v.get("tertiary").and_then(rate_window) {
        let label = string(v, "tertiaryLabel").unwrap_or_else(|| "Tertiary".to_string());
        windows.push(Window {
            label,
            lane: Lane::Tertiary,
            rate,
        });
    }
    Some(Provider {
        name: string(v, "displayName").unwrap_or_else(|| id.clone()),
        id,
        plan: string(v, "planName"),
        email: string(v, "accountEmail").or_else(|| string(v, "accountLabel")),
        updated_at: string(v, "updatedAt").and_then(|s| parse_date(&s)),
        error: string(v, "error"),
        windows,
    })
}

fn rate_window(v: &Value) -> Option<RateWindow> {
    if flag(v, "hiddenOnCard") {
        return None;
    }
    let used = num(v, "usedPercent")?;
    Some(RateWindow {
        used,
        remaining: num(v, "remainingPercent").unwrap_or(100.0 - used),
        minutes: num(v, "windowMinutes"),
        reset: string(v, "resetDescription"),
        resets_at: string(v, "resetsAt").and_then(|s| parse_date(&s)),
        regenerates: flag(v, "resetRegenerates"),
        informational: flag(v, "isInformational"),
        exhausted: flag(v, "isExhausted"),
        description_is_detail: flag(v, "descriptionIsDetail"),
        pace: v
            .get("pace")
            .filter(|p| p.is_object())
            .map(|p| pace(p, used)),
    })
}

fn pace(p: &Value, used: f64) -> Pace {
    Pace {
        stage: string(p, "stage").unwrap_or_else(|| "on_track".to_string()),
        delta: num(p, "deltaPercent").unwrap_or(0.0),
        expected: num(p, "expectedUsedPercent").unwrap_or(0.0),
        actual: num(p, "actualUsedPercent").unwrap_or(used),
        eta: num(p, "etaSeconds"),
        will_last: flag(p, "willLastToReset"),
        reset_window: flag(p, "resetWindow"),
    }
}

fn fallback_label(minutes: Option<f64>) -> Option<String> {
    let m = minutes?;
    let label = if m == SESSION_MINUTES {
        "Session"
    } else if m == WEEK_MINUTES {
        "Weekly"
    } else if m == 1440.0 {
        "Daily"
    } else {
        return None;
    };
    Some(label.to_string())
}

fn ago(n: i64, unit: &str) -> String {
    let plural = if n == 1 { "" } else { "s" };
    format!("{n} {unit}{plural} ago")
}

fn string(v: &Value, key: &str) -> Option<String> {
    v.get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn parse_date(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED3: &str = include_str!("../../eval/answer-key/seed3.json");
    const SPEND3: &str = r#"{"period":"30d","rows":[{"providerId":"codex","periodCost":0},{"providerId":"claude","periodCost":null},{"providerId":"gemini","periodCost":null}]}"#;

    #[test]
    fn codex_session_row_reads_left_pace_and_markers() {
        let raw: Vec<Value> = serde_json::from_str(SEED3).unwrap();
        let providers = providers_from_values(&raw);
        let card_rows = rows(&providers[0], Utc::now());
        let session = &card_rows[0];
        assert_eq!(session.percent_text, "66% left");
        assert_eq!(session.reset_text.as_deref(), Some("Resets in 2h 10m"));
        assert_eq!(
            session.meta_text.as_deref(),
            Some("6% in deficit · Lasts until reset")
        );
        assert_eq!(session.pace_percent, Some(72.0));
        assert!(session.pace_deficit);
        assert_eq!(session.markers, vec![10.0, 30.0]);
    }

    #[test]
    fn spend_total_is_an_estimate_while_providers_lack_spend() {
        let spend = load_spend_from(SPEND3).unwrap();
        assert_eq!(spend.total_text(), "~$0.00");
        assert_eq!(
            spend.caption(),
            "1 of 3 providers have spend · local/provider estimates"
        );
    }
}
