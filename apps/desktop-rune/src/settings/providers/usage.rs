//! Providers pane: usage rows, cost and usage details, the pace chart and the issue notice
//! (GPUI providers_pane/usage.rs, usage_details.rs, pace_chart.rs, cost.rs, issue_notice.rs). Piece C2b.
use chrono::{DateTime, Local, Utc};
use codexbar::core::ProviderId;
use codexbar::currency::{
    CURRENCIES, convert_amount, fallback_rates, normalize_preferred_currency, sanitize_rates,
};
use codexbar::locale::LocaleKey as K;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, col, el, row, text};
use rune_kit::Kit;
use serde_json::Value;

use crate::settings::{SettingsWin, ui};

const BAR_W: f32 = 260.0;
const BAR_H: f32 = 6.0;
const DEFICIT: u32 = 0xff3b30;
const RESERVE: u32 = 0x34c759;

mod chart;
mod details;
mod issue;

#[derive(Default)]
pub struct State {
    /// None follows Hide Personal Info (GPUI default_details_shown); Some is the user's choice.
    pub details_shown: Option<bool>,
    pub copied: bool,
}

pub fn sections(
    s: &SettingsWin,
    id: ProviderId,
    _cx: &mut Cx<SettingsWin>,
    _k: &Kit,
    _layer: &mut Vec<El>,
) -> Vec<El> {
    let Some(snap) = snapshot(s, id) else {
        return Vec::new();
    };
    let now = Utc::now();
    let rows = usage_rows(s, id, snap, now);
    let mut out = Vec::new();
    if !rows.is_empty() {
        out.push(ui::group(
            "provider-usage-group",
            Some(&s.t(K::ProviderUsage)),
            rows,
            None,
        ));
    }
    if let Some(cost) = cost_section(s, snap) {
        out.push(cost);
    }
    if let Some(details) = details::section(s, id, snap, now) {
        out.push(details);
    }
    if let Some(notice) = issue::notice(s, id, snap) {
        out.push(notice);
    }
    out
}

fn cost_section(s: &SettingsWin, snap: &Value) -> Option<El> {
    let cost = snap.get("cost").filter(|c| !c.is_null())?;
    let used = cost.get("used").and_then(Value::as_f64);
    let limit = cost.get("limit").and_then(Value::as_f64);
    let has_balance = cost.get("balance").is_some_and(|b| !b.is_null());
    let daily_empty = cost
        .get("daily")
        .and_then(Value::as_array)
        .is_none_or(|d| d.is_empty());
    if has_balance && limit.is_none() && used == Some(0.0) && daily_empty {
        return None;
    }
    let source = cost
        .get("currencyCode")
        .and_then(Value::as_str)
        .unwrap_or("USD");
    let mut rows = Vec::new();
    if let Some(used) = used {
        let original = cost.get("formattedUsed").and_then(Value::as_str);
        let value = cost_text(s, used, source, original);
        rows.push(cost_field(
            "provider-cost-used",
            &s.t(K::DetailCostUsed),
            value,
        ));
    }
    if let Some(limit) = limit {
        let original = cost.get("formattedLimit").and_then(Value::as_str);
        let value = cost_text(s, limit, source, original);
        rows.push(cost_field(
            "provider-cost-limit",
            &s.t(K::DetailCostLimit),
            value,
        ));
    }
    if let Some(resets) = cost
        .get("resetsAt")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
    {
        rows.push(cost_field(
            "provider-cost-resets",
            &s.t(K::DetailCostResets),
            resets.to_string(),
        ));
    }
    (!rows.is_empty()).then(|| {
        ui::group(
            "provider-cost-group",
            Some(&s.t(K::DetailCostTitle)),
            rows,
            None,
        )
    })
}

fn cost_field(key: &str, label: &str, value: String) -> El {
    let control = text(value)
        .font(TextStyle::new(12.0, 400.0))
        .color(ui::pal().text);
    ui::field(key, label, None, control)
}

/// Tauri formatCost: under AUTO the bridge's original formatted text wins; otherwise convert.
fn cost_text(s: &SettingsWin, amount: f64, source: &str, original: Option<&str>) -> String {
    let preferred = normalize_preferred_currency(&s.settings.preferred_currency_code);
    match original.filter(|o| !o.is_empty()) {
        Some(original) if preferred == "AUTO" => original.to_string(),
        _ => cost_amount(amount, source, &preferred),
    }
}

/// Converts a source-currency amount into the preferred currency, keeping the source text when conversion fails.
pub fn cost_amount(amount: f64, source: &str, preferred: &str) -> String {
    let source_text = format!("{source} {amount:.2}");
    if preferred == "AUTO" || preferred == source || !amount.is_finite() {
        return source_text;
    }
    let rates = sanitize_rates(&fallback_rates());
    let Some(converted) = convert_amount(amount, source, preferred, &rates) else {
        return source_text;
    };
    match CURRENCIES.iter().find(|info| info.code == preferred) {
        Some(info) => format!("{}{converted:.2}", info.symbol),
        None => format!("{preferred} {converted:.2}"),
    }
}

fn snapshot(s: &SettingsWin, id: ProviderId) -> Option<&Value> {
    s.providers
        .iter()
        .find(|v| v.get("providerId").and_then(Value::as_str) == Some(id.cli_name()))
}

fn flag(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Window cards in Tauri order: session, weekly, model-specific, tertiary, then extra windows.
fn windows<'a>(s: &SettingsWin, snap: &'a Value) -> Vec<(String, String, &'a Value)> {
    let slots = [
        (
            "primary",
            "primary",
            Some("primaryLabel"),
            K::ProviderSessionLabel,
        ),
        (
            "secondary",
            "secondary",
            Some("secondaryLabel"),
            K::ProviderWeeklyLabel,
        ),
        (
            "model-specific",
            "modelSpecific",
            None,
            K::DetailWindowModelSpecific,
        ),
        (
            "tertiary",
            "tertiary",
            Some("tertiaryLabel"),
            K::DetailWindowTertiary,
        ),
    ];
    let mut out = Vec::new();
    for (key, field, label_field, fallback) in slots {
        let label = label_field
            .and_then(|f| snap.get(f))
            .and_then(Value::as_str)
            .filter(|l| !l.is_empty())
            .map_or_else(|| s.t(fallback), str::to_string);
        if let Some(window) = snap.get(field).filter(|w| w.is_object()) {
            out.push((key.to_string(), label, window));
        }
    }
    for extra in snap
        .get("extraRateWindows")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(id), Some(window)) =
            (extra.get("id").and_then(Value::as_str), extra.get("window"))
        else {
            continue;
        };
        let title = extra
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_string();
        out.push((format!("extra-{id}"), title, window));
    }
    out
}

fn usage_rows(s: &SettingsWin, id: ProviderId, snap: &Value, now: DateTime<Utc>) -> Vec<El> {
    let hidden = s.settings.hidden_usage_item_ids(id);
    let pace_authoritative = snap
        .get("paceAuthoritative")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let display = Display {
        as_used: s.settings.show_as_used,
        relative: s.settings.reset_time_relative,
        replace_exhausted: s.settings.show_reset_when_exhausted,
        show_pace: s.settings.show_pace && pace_authoritative,
    };
    let mut rows = Vec::new();
    for (key, label, window) in windows(s, snap) {
        if hidden.contains(&key) || hidden.contains(&label) || flag(window, "hiddenOnCard") {
            continue;
        }
        rows.extend(usage_row(s, &label, window, &display, now));
    }
    rows
}

struct Display {
    as_used: bool,
    relative: bool,
    replace_exhausted: bool,
    show_pace: bool,
}

fn usage_row(
    s: &SettingsWin,
    label: &str,
    w: &Value,
    d: &Display,
    now: DateTime<Utc>,
) -> Option<El> {
    let pal = ui::pal();
    let title = text(label)
        .font(TextStyle::new(12.0, 600.0))
        .color(pal.text);
    let resets_at = w
        .get("resetsAt")
        .and_then(Value::as_str)
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc));
    let reset = reset_text(s, w, resets_at, d.relative, now);
    let reset_el = reset.map(|r| text(r).font(TextStyle::new(11.0, 400.0)).color(pal.text_2));
    if flag(w, "isInformational") {
        return Some(col().gap(6.0).child(title).children(reset_el));
    }
    let used = w.get("usedPercent").and_then(Value::as_f64)?;
    let exhausted = flag(w, "isExhausted");
    let regenerates = flag(w, "resetRegenerates");
    let shown = (if d.as_used { used } else { 100.0 - used }).clamp(0.0, 100.0);
    let replaces_percent = d.replace_exhausted
        && exhausted
        && resets_at.is_some_and(|r| r > now)
        && reset_el.is_some();
    let percent_el = (!replaces_percent).then(|| {
        text(percent_text(s, shown, d.as_used))
            .font(TextStyle::new(11.0, 400.0))
            .color(pal.text)
    });
    let tick = w
        .get("pace")
        .filter(|_| d.show_pace && used < 100.0 && !regenerates)
        .and_then(|p| {
            let expected = p.get("expectedUsedPercent").and_then(Value::as_f64)?;
            let actual = p.get("actualUsedPercent").and_then(Value::as_f64)?;
            let at = if d.as_used {
                expected
            } else {
                100.0 - expected
            };
            let color = if actual > expected {
                Color::srgb(DEFICIT)
            } else {
                Color::srgb(RESERVE)
            };
            Some((at.clamp(0.0, 100.0) as f32, color))
        });
    let mut card = col().gap(6.0).child(title);
    card = card.child(bar(shown as f32, tick, pal.accent));
    let head = row().gap(8.0).children(percent_el).children(reset_el);
    card = card.child(head);
    if exhausted {
        card = card.child(
            text(s.t(K::DetailWindowExhausted))
                .font(TextStyle::new(11.0, 400.0))
                .color(pal.error),
        );
    }
    Some(card)
}

fn percent_text(s: &SettingsWin, shown: f64, as_used: bool) -> String {
    let value = if shown > 0.0 && shown < 1.0 {
        "<1%".to_string()
    } else {
        format!("{}%", round_half_even(shown))
    };
    s.tf(
        if as_used {
            K::ProviderTextUsed
        } else {
            K::ProviderTextLeft
        },
        &[&value],
    )
}

/// Matches GPUI's round_half_even so the percent text agrees with Tauri.
fn round_half_even(v: f64) -> f64 {
    let r = v.round();
    if (v % 1.0).abs() == 0.5 && r % 2.0 != 0.0 {
        r - 1.0
    } else {
        r
    }
}

fn reset_text(
    s: &SettingsWin,
    w: &Value,
    resets_at: Option<DateTime<Utc>>,
    relative: bool,
    now: DateTime<Utc>,
) -> Option<String> {
    let Some(target) = resets_at else {
        if flag(w, "descriptionIsDetail") {
            return None;
        }
        return w
            .get("resetDescription")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string);
    };
    let secs = (target - now).num_milliseconds() as f64 / 1000.0;
    Some(if flag(w, "resetRegenerates") {
        match Span::of(secs) {
            Some(span) => s.tf(K::RegeneratesCountdown, &[&span.text()]),
            None => s.t(K::RegeneratesNow),
        }
    } else if !relative {
        s.tf(K::ResetsAtLabel, &[&absolute_reset(target, now)])
    } else {
        match Span::of(secs) {
            Some(span) => span.resets_in(s),
            None => s.t(K::ProviderTextResetsNow),
        }
    })
}

/// Countdown rounded up to whole minutes, as GPUI's countdown().
enum Span {
    DaysHours(i64, i64),
    DaysOnly(i64),
    HoursMinutes(i64, i64),
    HoursOnly(i64),
    Minutes(i64),
}

impl Span {
    fn of(seconds: f64) -> Option<Span> {
        if seconds < 1.0 {
            return None;
        }
        let total = (seconds / 60.0).ceil().max(1.0) as i64;
        let (days, hours, minutes) = (total / 1440, (total / 60) % 24, total % 60);
        Some(if days > 0 {
            if hours > 0 {
                Span::DaysHours(days, hours)
            } else {
                Span::DaysOnly(days)
            }
        } else if hours > 0 {
            if minutes > 0 {
                Span::HoursMinutes(hours, minutes)
            } else {
                Span::HoursOnly(hours)
            }
        } else {
            Span::Minutes(minutes)
        })
    }

    /// Bare duration such as "2h 10m", used inside "Regenerates in {}".
    fn text(&self) -> String {
        match self {
            Span::DaysHours(d, h) => format!("{d}d {h}h"),
            Span::DaysOnly(d) => format!("{d}d"),
            Span::HoursMinutes(h, m) => format!("{h}h {m}m"),
            Span::HoursOnly(h) => format!("{h}h"),
            Span::Minutes(m) => format!("{m}m"),
        }
    }

    fn resets_in(&self, s: &SettingsWin) -> String {
        match self {
            Span::DaysHours(d, h) => s.tf(K::ResetsInDaysHours, &[&d.to_string(), &h.to_string()]),
            Span::DaysOnly(d) => s.tf(K::ResetsInDaysOnly, &[&d.to_string()]),
            Span::HoursMinutes(h, m) => {
                s.tf(K::ResetsInHoursMinutes, &[&h.to_string(), &m.to_string()])
            }
            Span::HoursOnly(h) => s.tf(K::ResetsInHoursOnly, &[&h.to_string()]),
            Span::Minutes(m) => s.tf(K::ResetsInMinutes, &[&m.to_string()]),
        }
    }
}

/// Local "3:45 PM" on the same day, "Dec 18, 3:45 PM" otherwise.
fn absolute_reset(target: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let (t, n) = (target.with_timezone(&Local), now.with_timezone(&Local));
    let time = t.format("%-I:%M %p").to_string();
    if t.date_naive() == n.date_naive() {
        time
    } else {
        format!("{}, {time}", t.format("%b %-d"))
    }
}

/// Track with a fill and an optional pace tick, built from the same cut points as panel/mod.rs bar().
fn bar(fill: f32, tick: Option<(f32, Color)>, accent: Color) -> El {
    let fill_x = BAR_W * fill / 100.0;
    let overlay = tick.map(|(p, c)| ((BAR_W * p / 100.0 - 1.0).clamp(0.0, BAR_W - 2.0), c));
    let mut cuts: Vec<f32> = vec![0.0, fill_x, BAR_W];
    if let Some((x, _)) = overlay {
        cuts.push(x);
        cuts.push(x + 2.0);
    }
    cuts.sort_by(f32::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    let mut bar_row = row().size(BAR_W, BAR_H).radius(BAR_H / 2.0);
    for pair in cuts.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let mid = (a + b) / 2.0;
        let color = match overlay {
            Some((x, c)) if mid >= x && mid < x + 2.0 => c,
            _ if mid < fill_x => accent,
            _ => ui::tint(0.1),
        };
        bar_row = bar_row.child(el().size(b - a, BAR_H).fill(color));
    }
    bar_row
}
