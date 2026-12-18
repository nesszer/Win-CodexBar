//! Usage & Spend data helpers: formatting, the per-currency totals, the
//! hidden-source filter and the JSON export. Plain logic, no UI.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codexbar::currency::CURRENCIES;
use serde_json::Value;

mod spend;

/// Largest export the Tauri build writes (`write_usage_spend_export`).
pub const EXPORT_LIMIT_BYTES: usize = 8 * 1024 * 1024;

/// Seed file read by the proof harness (`CODEXBAR_SEED_SPEND_JSON`).
const SEED_ENV: &str = "CODEXBAR_SEED_SPEND_JSON";

/// How long a live summary is reused before the local logs are scanned again.
const LIVE_TTL: Duration = Duration::from_secs(60);

/// The last live summary and when it was built.
static LIVE_CACHE: Mutex<Option<(Instant, Value)>> = Mutex::new(None);

/// True while a background scan of the local cost logs is running.
static BUILDING: AtomicBool = AtomicBool::new(false);

/// The spend summary the overview renders. With `CODEXBAR_SEED_SPEND_JSON` set it
/// is the seed file. Otherwise it is the last live build from the local cost
/// logs; when that is missing or older than `LIVE_TTL`, a background thread
/// rescans and pushes the result into the open Settings window. The UI thread
/// never scans (the first scan of a large log folder takes minutes).
pub fn load_summary() -> Value {
    if let Some(seed) = seed_summary() {
        return seed;
    }
    let cached = LIVE_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let fresh = cached
        .as_ref()
        .is_some_and(|(built_at, _)| built_at.elapsed() < LIVE_TTL);
    if !fresh {
        start_live_build();
    }
    cached
        .map(|(_, value)| value)
        .unwrap_or_else(|| serde_json::json!({ "rows": [] }))
}

fn start_live_build() {
    if BUILDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("usage-spend-scan".into())
        .spawn(|| {
            let value = serde_json::to_value(spend::summary(&[], None, false))
                .unwrap_or_else(|_| serde_json::json!({ "rows": [] }));
            *LIVE_CACHE
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some((Instant::now(), value.clone()));
            BUILDING.store(false, Ordering::Release);
            if let Some(handle) = super::super::handle() {
                handle.update(move |s, _| s.panes.usage_spend.overview.summary = Some(value));
            }
        });
    if spawned.is_err() {
        BUILDING.store(false, Ordering::Release);
    }
}

fn seed_summary() -> Option<Value> {
    let raw = std::env::var(SEED_ENV)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok());
    raw.and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(Value::is_object)
}

pub fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `formatUsd`: currency symbol, thousands, two decimals; "—" when unknown.
pub fn format_money(amount: Option<f64>, currency: &str) -> String {
    let Some(amount) = amount.filter(|a| a.is_finite()) else {
        return "—".to_string();
    };
    let cents = (amount.abs() * 100.0).round() as u64;
    let symbol = if currency.eq_ignore_ascii_case("USD") {
        "$".to_string()
    } else {
        CURRENCIES
            .iter()
            .find(|c| c.code.eq_ignore_ascii_case(currency))
            .map(|c| c.symbol.to_string())
            .unwrap_or_else(|| format!("{currency} "))
    };
    let sign = if amount < 0.0 && cents > 0 { "-" } else { "" };
    format!(
        "{sign}{symbol}{}.{:02}",
        group_thousands(cents / 100),
        cents % 100
    )
}

/// `formatCompactTokens`: en-US compact, at most one fraction digit.
pub fn format_compact(n: Option<f64>) -> String {
    let Some(n) = n.filter(|n| n.is_finite()) else {
        return "—".to_string();
    };
    const UNITS: [(f64, &str); 4] = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")];
    let abs = n.abs();
    for (i, (scale, unit)) in UNITS.iter().enumerate() {
        if abs >= *scale {
            let v = (abs / scale * 10.0).round() / 10.0;
            // 999.95K rounds to 1000K; Intl shows the next unit.
            if v >= 1000.0 && i > 0 {
                let (s2, u2) = UNITS[i - 1];
                return trim_point(n.signum() * (abs / s2 * 10.0).round() / 10.0, u2);
            }
            return trim_point(n.signum() * v, unit);
        }
    }
    trim_point(n.round(), "")
}

fn trim_point(v: f64, unit: &str) -> String {
    let s = format!("{v:.1}");
    let s = s.strip_suffix(".0").unwrap_or(&s);
    format!("{s}{unit}")
}

pub fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

pub fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// `visibleUsageSpendSummary`: hidden sources drop out of rows, the
/// contract and the trend.
pub fn visible_summary(summary: &Value, hidden: &[String]) -> Value {
    let is_hidden = |id: &str| hidden.iter().any(|h| h.eq_ignore_ascii_case(id));
    let mut out = summary.clone();
    if let Some(rows) = out.get_mut("rows").and_then(Value::as_array_mut) {
        rows.retain(|r| !is_hidden(string(r, "providerId")));
    }
    let contract_id = summary
        .get("contract")
        .map(|c| string(c, "providerId").to_string())
        .unwrap_or_default();
    if is_hidden(&contract_id) {
        if let Some(c) = out.get_mut("contract").and_then(Value::as_object_mut) {
            for key in [
                "models",
                "projects",
                "conversations",
                "daily",
                "hourlyActivity",
            ] {
                if let Some(slot) = c.get_mut(key) {
                    *slot = Value::Array(Vec::new());
                }
            }
        }
    }
    if let Some(groups) = out.get_mut("modelGroups").and_then(Value::as_array_mut) {
        groups.retain(|g| !is_hidden(string(g, "providerId")));
    }
    out
}

pub struct CurrencyTotal {
    pub currency: String,
    pub cost: Option<f64>,
    pub tokens: Option<f64>,
    pub sources: usize,
}

/// `spendTotalsByCurrency`: USD first, then by code.
pub fn totals_by_currency(rows: &[Value]) -> Vec<CurrencyTotal> {
    let mut by: BTreeMap<String, CurrencyTotal> = BTreeMap::new();
    for row in rows {
        let mut currency = string(row, "currency").to_ascii_uppercase();
        if currency.is_empty() {
            currency = "USD".to_string();
        }
        let entry = by.entry(currency.clone()).or_insert(CurrencyTotal {
            currency,
            cost: None,
            tokens: None,
            sources: 0,
        });
        if let Some(c) = num(row, "periodCost") {
            entry.cost = Some(entry.cost.unwrap_or(0.0) + c);
        }
        if let Some(t) = num(row, "periodTokens") {
            entry.tokens = Some(entry.tokens.unwrap_or(0.0) + t);
        }
        entry.sources += 1;
    }
    let mut out: Vec<CurrencyTotal> = by.into_values().collect();
    out.sort_by_key(|t| (t.currency != "USD", t.currency.clone()));
    out
}

/// The JSON written by Copy JSON and Save JSON: the visible summary without
/// the token activity grid.
pub fn export_payload(summary: &Value, hidden: &[String]) -> Result<String, String> {
    let mut visible = visible_summary(summary, hidden);
    if let Some(o) = visible.as_object_mut() {
        o.remove("tokenActivity");
    }
    serde_json::to_string_pretty(&visible).map_err(|e| e.to_string())
}

pub fn export_file_name(summary: &Value) -> String {
    let day = string(summary, "reportingDay");
    let day = if day.is_empty() { "report" } else { day };
    format!("codexbar-usage-spend-{day}.json")
}

/// Writes the export, refusing payloads over the Tauri limit.
pub fn write_export(path: &Path, payload: &str) -> Result<(), String> {
    if payload.len() > EXPORT_LIMIT_BYTES {
        return Err("Usage & Spend export exceeds 8 MiB".to_string());
    }
    std::fs::write(path, payload).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_matches_intl() {
        assert_eq!(format_money(Some(126.3), "USD"), "$126.30");
        assert_eq!(format_money(Some(1234567.891), "USD"), "$1,234,567.89");
        assert_eq!(format_money(None, "USD"), "—");
    }

    #[test]
    fn compact_matches_intl() {
        assert_eq!(format_compact(Some(21_030_000.0)), "21M");
        assert_eq!(format_compact(Some(2_884_000.0)), "2.9M");
        assert_eq!(format_compact(Some(999_960.0)), "1M");
        assert_eq!(format_compact(Some(512.0)), "512");
        assert_eq!(format_compact(None), "—");
    }

    #[test]
    fn hidden_sources_drop_rows() {
        let s = serde_json::json!({"rows": [{"providerId": "codex"}, {"providerId": "claude"}],
            "contract": {"providerId": "all", "daily": [{"day": "2026-12-01"}]}});
        let v = visible_summary(&s, &["codex".to_string()]);
        assert_eq!(array(&v, "rows").len(), 1);
        assert_eq!(array(&v["contract"], "daily").len(), 1);
    }

    #[test]
    fn totals_put_usd_first() {
        let rows = vec![
            serde_json::json!({"currency": "EUR", "periodCost": 1.0}),
            serde_json::json!({"periodCost": 2.0, "periodTokens": 5.0}),
            serde_json::json!({"currency": "USD", "periodCost": 3.0}),
        ];
        let t = totals_by_currency(&rows);
        assert_eq!(t[0].currency, "USD");
        assert_eq!(t[0].cost, Some(5.0));
        assert_eq!(t[0].sources, 2);
        assert_eq!(t[1].currency, "EUR");
    }
}
