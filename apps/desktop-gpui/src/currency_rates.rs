//! Live exchange rates for the preferred-currency amounts (Tauri: commands/currency.rs).
//! `current_rates()` never touches the network: it merges the offline table with the last
//! persisted fetch. `refresh_if_stale` fetches off the UI thread when the preference is not
//! AUTO and the persisted rates are older than 24 h, then saves them to currency-rates.json
//! (the same file and shape Tauri writes) and redraws the tray and flyout.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use codexbar::currency::{PreferredCurrency, fallback_rates, sanitize_rates};
use codexbar::settings::Settings;
use gpui::App;
use serde::{Deserialize, Serialize};

const CACHE_MAX_AGE_SECS: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedRates {
    fetched_at_unix: i64,
    rates: HashMap<String, f64>,
}

/// The persisted fetch, read from disk once on first use.
static PERSISTED: OnceLock<Mutex<Option<PersistedRates>>> = OnceLock::new();

fn persisted() -> MutexGuard<'static, Option<PersistedRates>> {
    PERSISTED
        .get_or_init(|| Mutex::new(read_persisted()))
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The merged rate table the preferred-currency amounts convert with. Reads memory only.
pub fn current_rates() -> HashMap<String, f64> {
    merged_rates(persisted().as_ref())
}

/// Fetch live rates off the UI thread when the preference is not AUTO and the cache is stale.
pub fn refresh_if_stale(cx: &mut App, preferred_code: &str) {
    if PreferredCurrency::parse(preferred_code).is_auto() {
        return;
    }
    let now = now_unix();
    if persisted()
        .as_ref()
        .is_some_and(|cached| is_fresh(cached.fetched_at_unix, now))
    {
        return;
    }
    let task = cx.background_executor().spawn(async move {
        let rates = fetch_blocking()?;
        let entry = PersistedRates {
            fetched_at_unix: now,
            rates,
        };
        persist(&entry);
        Some(entry)
    });
    cx.spawn(async move |cx| {
        let Some(entry) = task.await else {
            return;
        };
        cx.update(|cx| {
            *persisted() = Some(entry);
            crate::tray::sync(cx);
            crate::settings_changed(cx);
        })
    })
    .detach();
}

/// Startup and the preferred-currency change both refresh through here.
pub fn refresh_for_saved_preference(cx: &mut App) {
    refresh_if_stale(cx, &Settings::load().preferred_currency_code);
}

fn fetch_blocking() -> Option<HashMap<String, f64>> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    match runtime.block_on(codexbar::currency::fetch_exchange_rates()) {
        Ok(rates) => Some(rates),
        Err(error) => {
            eprintln!("currency rates unavailable; using cached or offline rates: {error}");
            None
        }
    }
}

/// Fresh when the fetch is at most 24 h old. A fetch time in the future is not fresh.
fn is_fresh(fetched_at_unix: i64, now: i64) -> bool {
    let age = now.saturating_sub(fetched_at_unix);
    (0..CACHE_MAX_AGE_SECS).contains(&age)
}

/// The offline table, with the persisted fetch's sanitized rates on top.
fn merged_rates(cached: Option<&PersistedRates>) -> HashMap<String, f64> {
    let mut rates = sanitize_rates(&fallback_rates());
    if let Some(cached) = cached {
        rates.extend(sanitize_rates(&cached.rates));
    }
    rates
}

fn read_persisted() -> Option<PersistedRates> {
    let text = std::fs::read_to_string(cache_path()?).ok()?;
    let mut entry: PersistedRates = serde_json::from_str(&text).ok()?;
    entry.rates = sanitize_rates(&entry.rates);
    (!entry.rates.is_empty()).then_some(entry)
}

fn persist(entry: &PersistedRates) {
    let Some(path) = cache_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let result = serde_json::to_vec_pretty(entry)
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            codexbar::atomic_file::write_atomic(&path, &bytes).map_err(|error| format!("{error:#}"))
        });
    if let Err(error) = result {
        eprintln!("currency rates: save: {error}");
    }
}

fn cache_path() -> Option<PathBuf> {
    Settings::settings_path()?
        .parent()
        .map(|parent| parent.join("currency-rates.json"))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn cached(fetched_at_unix: i64, rates: &[(&str, f64)]) -> PersistedRates {
        PersistedRates {
            fetched_at_unix,
            rates: rates.iter().map(|(c, r)| ((*c).to_string(), *r)).collect(),
        }
    }

    #[test]
    fn freshness_is_under_24_hours_and_rejects_future_fetches() {
        assert!(is_fresh(NOW - 100, NOW));
        assert!(is_fresh(NOW - CACHE_MAX_AGE_SECS + 1, NOW));
        assert!(!is_fresh(NOW - CACHE_MAX_AGE_SECS, NOW));
        assert!(!is_fresh(NOW + 5, NOW));
    }

    #[test]
    fn merge_overlays_sanitized_cached_rates_on_the_offline_table() {
        let offline = sanitize_rates(&fallback_rates());
        assert_eq!(merged_rates(None), offline);

        let merged = merged_rates(Some(&cached(
            NOW,
            &[("USD", 1.0), ("EUR", 0.5), ("XXX", 9.0)],
        )));
        assert_eq!(merged.get("EUR"), Some(&0.5));
        assert!(!merged.contains_key("XXX"));
        assert_eq!(merged.get("USD"), Some(&1.0));
    }

    #[test]
    fn merge_ignores_a_cache_whose_usd_base_is_not_one() {
        let offline = sanitize_rates(&fallback_rates());
        let merged = merged_rates(Some(&cached(NOW, &[("USD", 2.0), ("EUR", 0.5)])));
        assert_eq!(merged, offline);
    }
}
