//! Cursor dashboard token-cost events (upstream #1745).
//!
//! `POST /api/dashboard/get-filtered-usage-events` — per-model API-rate totals
//! from `tokenUsage.totalCents` and plan-metered totals from `chargedCents`.

use chrono::{DateTime, Duration, TimeZone, Utc};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use crate::core::{CostSnapshot, CostUsagePricing, NamedRateWindow, ProviderError, RateWindow};

use super::list_prices;

const EVENTS_PATH: &str = "/api/dashboard/get-filtered-usage-events";
const PAGE_SIZE: usize = 200;
/// Keep fetches bounded for menu-bar refresh latency.
const MAX_PAGES: usize = 5;

/// Why the events request produced no report. A 403 is a cost-only rejection
/// (geo or permission block on this endpoint): the usage session that
/// authenticated the quota request is still good, so it must never be
/// reported as `ProviderError::AuthRequired`.
#[derive(Debug, thiserror::Error)]
pub(super) enum TokenCostError {
    #[error("Cursor rejected the usage events request (HTTP 403)")]
    CostRequestForbidden,
    #[error(transparent)]
    Provider(#[from] ProviderError),
}

#[derive(Debug)]
struct UsageEventsPage {
    total_usage_events_count: Option<i64>,
    usage_events_display: Vec<UsageEvent>,
}

impl<'de> Deserialize<'de> for UsageEventsPage {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let object = value
            .as_object()
            .ok_or_else(|| D::Error::custom("Cursor usage events response must be an object"))?;
        if object.is_empty() {
            return Ok(Self {
                total_usage_events_count: Some(0),
                usage_events_display: Vec::new(),
            });
        }
        if object.contains_key("error") {
            return Err(D::Error::custom(
                "Cursor usage events error envelope is not an empty result",
            ));
        }

        let total_usage_events_count = match object.get("totalUsageEventsCount") {
            Some(value) => {
                let count = strict_i64(value).ok_or_else(|| {
                    D::Error::custom("Cursor usage event count must be a finite integer")
                })?;
                if count < 0 {
                    return Err(D::Error::custom(
                        "Cursor usage event count cannot be negative",
                    ));
                }
                Some(count)
            }
            None => None,
        };
        if object.len() == 1 && total_usage_events_count.is_some() {
            return Ok(Self {
                total_usage_events_count,
                usage_events_display: Vec::new(),
            });
        }

        let events = object
            .get("usageEventsDisplay")
            .ok_or_else(|| D::Error::custom("Cursor usage events array is missing"))?;
        if !events.is_array() {
            return Err(D::Error::custom(
                "Cursor usage events field must be an array",
            ));
        }
        let usage_events_display = serde_json::from_value(events.clone())
            .map_err(|error| D::Error::custom(format!("Cursor usage events: {error}")))?;
        Ok(Self {
            total_usage_events_count,
            usage_events_display,
        })
    }
}

#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct UsageEvent {
    #[serde(
        default,
        deserialize_with = "deserialize_opt_i64",
        rename = "timestamp"
    )]
    timestamp_ms: Option<i64>,
    model: Option<String>,
    token_usage: Option<EventTokenUsage>,
    #[serde(default, deserialize_with = "deserialize_opt_f64")]
    charged_cents: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum EventCost {
    Valid(f64),
    Omitted,
    Invalid,
}

#[derive(Debug, Clone)]
struct EventTokenUsage {
    input_tokens: i64,
    output_tokens: i64,
    cache_write_tokens: i64,
    cache_read_tokens: i64,
    cost: EventCost,
}

impl<'de> Deserialize<'de> for EventTokenUsage {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        let object = value
            .as_object()
            .ok_or_else(|| D::Error::custom("Cursor token usage must be an object"))?;
        let count = |key: &str| object.get(key).and_then(strict_i64).unwrap_or(0);
        let cost = match object.get("totalCents") {
            None | Some(Value::Null) => EventCost::Omitted,
            Some(value) => match finite_f64(value) {
                Some(cents) if cents >= 0.0 => EventCost::Valid(cents),
                _ => EventCost::Invalid,
            },
        };
        Ok(Self {
            input_tokens: count("inputTokens"),
            output_tokens: count("outputTokens"),
            cache_write_tokens: count("cacheWriteTokens"),
            cache_read_tokens: count("cacheReadTokens"),
            cost,
        })
    }
}

impl EventTokenUsage {
    fn validated_counts(&self) -> Option<(u64, u64, u64, u64)> {
        let input = u64::try_from(self.input_tokens).ok()?;
        let output = u64::try_from(self.output_tokens).ok()?;
        let cache_write = u64::try_from(self.cache_write_tokens).ok()?;
        let cache_read = u64::try_from(self.cache_read_tokens).ok()?;
        let total = input
            .checked_add(output)?
            .checked_add(cache_write)?
            .checked_add(cache_read)?;
        (total > 0).then_some((input, output, cache_write, cache_read))
    }
}

#[derive(Debug, Clone, Default)]
pub struct CursorTokenCostReport {
    /// Sum of vendor list-price cents (API rate) converted to USD.
    pub api_rate_usd: f64,
    /// Sum of plan-metered chargedCents when every event has a value.
    pub metered_usd: Option<f64>,
    /// Per-model API-rate spend for extra tray windows.
    pub by_model_usd: Vec<(String, f64)>,
    /// Vendor-reported list-price requests.
    pub priced_requests: u32,
    /// Requests estimated from model pricing because Cursor omitted totalCents.
    pub estimated_requests: u32,
    /// Requests whose API-rate cost is unknown or invalid.
    pub unpriced_requests: u32,
}

impl CursorTokenCostReport {
    pub fn to_extra_windows(&self) -> Vec<NamedRateWindow> {
        let mut out = Vec::new();
        let max = self
            .by_model_usd
            .iter()
            .map(|(_, c)| *c)
            .fold(0.0_f64, |a, b| a.max(b))
            .max(0.01);
        for (model, cost) in self.by_model_usd.iter().take(6) {
            let percent = ((cost / max) * 100.0).clamp(0.0, 100.0);
            let mut window = RateWindow::new(percent);
            window.is_informational = true;
            window.reset_description = Some(format!("${cost:.2} API-rate"));
            out.push(NamedRateWindow::new(
                format!("cursor-model-{}", sanitize_id(model)),
                model.clone(),
                window,
            ));
        }
        out
    }

    pub fn merge_into_cost(&self, base: Option<CostSnapshot>) -> Option<CostSnapshot> {
        if self.api_rate_usd <= 0.0 && self.metered_usd.unwrap_or(0.0) <= 0.0 {
            return base;
        }
        let used = self
            .metered_usd
            .filter(|v| *v > 0.0)
            .unwrap_or(self.api_rate_usd);
        let period = if self.metered_usd.is_some() {
            "Token cost (metered, billing window)"
        } else if self.unpriced_requests > 0 {
            "Token cost (API-rate partial, billing window)"
        } else if self.estimated_requests > 0 {
            "Token cost (API-rate estimate, billing window)"
        } else {
            "Token cost (API-rate, billing window)"
        };
        if let Some(mut base) = base {
            // Prefer richer token-cost used when base is plan/on-demand only.
            if base.used < used {
                base.used = used;
            }
            base.period = period.into();
            return Some(base);
        }
        Some(CostSnapshot::new(used, "USD", period))
    }
}

fn sanitize_id(model: &str) -> String {
    model
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

pub(super) async fn fetch_token_cost_report(
    client: &reqwest::Client,
    base_url: &str,
    cookie_header: &str,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
) -> Result<CursorTokenCostReport, TokenCostError> {
    let mut all = Vec::new();
    let mut expected_total: Option<i64> = None;
    for page in 1..=MAX_PAGES {
        let page_body = fetch_page(client, base_url, cookie_header, page, since, until).await?;
        if let Some(total) = page_body.total_usage_events_count {
            expected_total = Some(total.max(0));
        }
        if page_body.usage_events_display.is_empty() {
            break;
        }
        let count = page_body.usage_events_display.len();
        all.extend(page_body.usage_events_display);
        if count < PAGE_SIZE {
            break;
        }
        // Collected events are bounded by MAX_PAGES * PAGE_SIZE, so the
        // length always fits in i64.
        #[expect(
            clippy::cast_possible_wrap,
            reason = "event count bounded by MAX_PAGES * PAGE_SIZE"
        )]
        let collected = all.len() as i64;
        if let Some(expected) = expected_total
            && collected >= expected
        {
            break;
        }
    }
    Ok(summarize_events(&all))
}

async fn fetch_page(
    client: &reqwest::Client,
    base_url: &str,
    cookie_header: &str,
    page: usize,
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
) -> Result<UsageEventsPage, TokenCostError> {
    let url = format!("{base_url}{EVENTS_PATH}");
    let body = json!({
        "page": page,
        "pageSize": PAGE_SIZE,
        "startDate": since.map(|d| d.timestamp_millis().to_string()),
        "endDate": until.map(|d| d.timestamp_millis().to_string()),
    });
    let response = client
        .post(&url)
        .header("Cookie", cookie_header)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        // Cursor enforces CSRF on its dashboard POST endpoints (upstream
        // CursorUsageEventsFetcher): a matching Origin is required.
        .header("Origin", base_url)
        .json(&body)
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(ProviderError::from)?;
    match response.status().as_u16() {
        401 => return Err(ProviderError::AuthRequired.into()),
        403 => return Err(TokenCostError::CostRequestForbidden),
        _ => {}
    }
    if !response.status().is_success() {
        return Err(ProviderError::Other(format!(
            "Cursor usage events returned {}",
            response.status()
        ))
        .into());
    }
    response
        .json()
        .await
        .map_err(|e| ProviderError::Parse(format!("Cursor usage events: {e}")).into())
}

fn summarize_events(events: &[UsageEvent]) -> CursorTokenCostReport {
    use std::collections::{HashMap, HashSet};

    let mut by_model: HashMap<String, f64> = HashMap::new();
    let mut invalid_models: HashSet<String> = HashSet::new();
    let mut metered_cents = 0.0;
    let mut metered_complete = true;
    let mut saw_metered_event = false;
    let mut priced_requests = 0u32;
    let mut estimated_requests = 0u32;
    let mut unpriced_requests = 0u32;

    for event in events {
        let Some(timestamp_ms) = event.timestamp_ms.filter(|value| *value > 0) else {
            continue;
        };

        saw_metered_event = true;
        match event
            .charged_cents
            .filter(|value| value.is_finite() && *value >= 0.0)
        {
            Some(cents) => {
                let next = metered_cents + cents;
                if next.is_finite() {
                    metered_cents = next;
                } else {
                    metered_complete = false;
                }
            }
            None => metered_complete = false,
        }

        let Some(usage) = event.token_usage.as_ref() else {
            continue;
        };
        if usage.validated_counts().is_none() {
            continue;
        }
        let model = event
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("unknown")
            .to_string();

        match usage.cost {
            EventCost::Valid(cents) if cents.is_finite() && cents >= 0.0 => {
                priced_requests = priced_requests.saturating_add(1);
                add_model_cost(&mut by_model, &mut invalid_models, &model, cents);
            }
            EventCost::Omitted => {
                if let Some(cents) = estimated_list_price_cents(usage, &model, timestamp_ms) {
                    estimated_requests = estimated_requests.saturating_add(1);
                    add_model_cost(&mut by_model, &mut invalid_models, &model, cents);
                } else {
                    unpriced_requests = unpriced_requests.saturating_add(1);
                }
            }
            EventCost::Invalid | EventCost::Valid(_) => {
                unpriced_requests = unpriced_requests.saturating_add(1);
                invalid_models.insert(model.clone());
                by_model.remove(&model);
            }
        }
    }

    let mut by_model_usd: Vec<(String, f64)> = by_model
        .into_iter()
        .filter(|(model, _)| !invalid_models.contains(model))
        .map(|(model, cents)| (model, cents / 100.0))
        .filter(|(_, usd)| usd.is_finite() && *usd > 0.0)
        .collect();
    by_model_usd.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    let api_rate_usd = by_model_usd.iter().map(|(_, usd)| *usd).sum();

    CursorTokenCostReport {
        api_rate_usd,
        metered_usd: if saw_metered_event && metered_complete {
            Some(metered_cents / 100.0)
        } else {
            None
        },
        by_model_usd,
        priced_requests,
        estimated_requests,
        unpriced_requests,
    }
}

fn add_model_cost(
    by_model: &mut std::collections::HashMap<String, f64>,
    invalid_models: &mut std::collections::HashSet<String>,
    model: &str,
    cents: f64,
) {
    if invalid_models.contains(model) {
        return;
    }
    let next = by_model.get(model).copied().unwrap_or(0.0) + cents;
    if next.is_finite() && next >= 0.0 {
        by_model.insert(model.to_string(), next);
    } else {
        invalid_models.insert(model.to_string());
        by_model.remove(model);
    }
}

fn estimated_list_price_cents(
    usage: &EventTokenUsage,
    model: &str,
    timestamp_ms: i64,
) -> Option<f64> {
    if usage.cost != EventCost::Omitted {
        return None;
    }
    let (input, output, cache_write, cache_read) = usage.validated_counts()?;
    let event_at = Utc.timestamp_millis_opt(timestamp_ms).single()?;
    let pricing_day = event_at.date_naive();

    let codex_input = input.checked_add(cache_read)?.checked_add(cache_write)?;
    if let Some(usd) = CostUsagePricing::codex_cost_usd_at_date(
        model,
        codex_input,
        cache_read,
        output,
        pricing_day,
    ) {
        let cents = usd * 100.0;
        return cents.is_finite().then_some(cents);
    }

    if let Some(cents) =
        claude_list_price_cents(model, input, output, cache_write, cache_read, event_at)
    {
        return Some(cents);
    }
    grok_and_composer_list_price_cents(model, input, output, cache_write, cache_read)
}

/// Claude-routed list price in cents, or None when the Claude catalog has no row.
fn claude_list_price_cents(
    model: &str,
    input: u64,
    output: u64,
    cache_write: u64,
    cache_read: u64,
    event_at: DateTime<Utc>,
) -> Option<f64> {
    let alias = cursor_claude_catalog_model(model);
    let input = i32::try_from(input).ok()?;
    let output = i32::try_from(output).ok()?;
    let cache_write = i32::try_from(cache_write).ok()?;
    let cache_read = i32::try_from(cache_read).ok()?;
    CostUsagePricing::claude_cost_usd_at_date(
        &alias,
        Some(event_at),
        input,
        cache_read,
        cache_write,
        output,
    )
    .and_then(|usd| {
        let cents = usd * 100.0;
        cents.is_finite().then_some(cents)
    })
}

/// Grok and Composer list price in cents, tried after the Codex and Claude routes miss.
/// Grok uses the models.dev `xai` row first, then exact-ID bundled rows. Bundled rows have
/// no cache-write rate, so a bundled price is skipped when the event wrote cache tokens.
fn grok_and_composer_list_price_cents(
    model: &str,
    input: u64,
    output: u64,
    cache_write: u64,
    cache_read: u64,
) -> Option<f64> {
    // The inclusive prompt size (cache reads and writes are subsets) selects the tier.
    let prompt = input.checked_add(cache_read)?.checked_add(cache_write)?;
    let catalog_pricing = if model.starts_with("grok-") {
        list_prices::xai_catalog_pricing(model)
    } else {
        None
    };
    let usd = match catalog_pricing {
        Some(pricing) => {
            CostUsagePricing::models_dev_cost_usd(&pricing, prompt, cache_read, cache_write, output)
        }
        None => {
            if cache_write > 0 {
                return None;
            }
            let pricing = list_prices::bundled_pricing(model)?;
            CostUsagePricing::models_dev_cost_usd(&pricing, prompt, cache_read, 0, output)
        }
    };
    let cents = usd * 100.0;
    cents.is_finite().then_some(cents)
}

fn cursor_claude_catalog_model(model: &str) -> String {
    let Some(rest) = model.strip_prefix("claude-") else {
        return model.to_string();
    };
    let mut parts = rest.splitn(3, '-');
    let Some(version) = parts.next() else {
        return model.to_string();
    };
    let Some(family) = parts.next() else {
        return model.to_string();
    };
    if !matches!(family, "sonnet" | "opus" | "haiku") {
        return model.to_string();
    }
    let Some((major, minor)) = version.split_once('.') else {
        return model.to_string();
    };
    if major.is_empty()
        || minor.is_empty()
        || !major.chars().all(|ch| ch.is_ascii_digit())
        || !minor.chars().all(|ch| ch.is_ascii_digit())
    {
        return model.to_string();
    }
    match parts.next() {
        Some(suffix) if !suffix.is_empty() => format!("claude-{family}-{major}-{minor}-{suffix}"),
        _ => format!("claude-{family}-{major}-{minor}"),
    }
}

/// Default lookback when billing cycle start is unknown: 30 days.
pub fn default_since() -> DateTime<Utc> {
    Utc::now() - Duration::days(30)
}

fn finite_f64(value: &Value) -> Option<f64> {
    let parsed = value
        .as_f64()
        .or_else(|| value.as_i64().map(|number| number as f64))
        .or_else(|| value.as_u64().map(|number| number as f64))
        .or_else(|| value.as_str()?.trim().parse::<f64>().ok())?;
    parsed.is_finite().then_some(parsed)
}

fn strict_i64(value: &Value) -> Option<i64> {
    if let Some(number) = value.as_i64() {
        return Some(number);
    }
    if let Some(number) = value.as_u64() {
        return i64::try_from(number).ok();
    }
    if let Some(text) = value.as_str() {
        let text = text.trim();
        if let Ok(number) = text.parse::<i64>() {
            return Some(number);
        }
    }
    let parsed = value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse::<f64>().ok())?;
    if !parsed.is_finite()
        || parsed.fract() != 0.0
        || parsed < i64::MIN as f64
        || parsed > i64::MAX as f64
    {
        return None;
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "range and integrality are checked before the cast"
    )]
    Some(parsed as i64)
}
fn deserialize_opt_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(strict_i64(&value))
}

fn deserialize_opt_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    struct V;
    impl<'de> Visitor<'de> for V {
        type Value = Option<f64>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("number or string number")
        }
        fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
            Ok(if v.is_finite() { Some(v) } else { None })
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
            Ok(Some(v as f64))
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
            Ok(Some(v as f64))
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
            Ok(v.parse().ok().filter(|n: &f64| n.is_finite()))
        }
    }
    deserializer.deserialize_any(V)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn events_status(status: usize) -> Result<CursorTokenCostReport, TokenCostError> {
        let mut server = mockito::Server::new_async().await;
        let origin = server.url();
        let mock = server
            .mock("POST", EVENTS_PATH)
            .match_header("origin", origin.as_str())
            .with_status(status)
            .with_body("{}")
            .create_async()
            .await;
        let client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("the test client should build");
        let result = fetch_token_cost_report(&client, &origin, "cookie=1", None, None).await;
        mock.assert_async().await;
        result
    }

    #[tokio::test]
    async fn sends_origin_and_reads_an_empty_success() {
        let report = events_status(200).await.expect("empty result is a report");
        assert_eq!(report.api_rate_usd, 0.0);
    }

    #[tokio::test]
    async fn forbidden_is_a_cost_only_rejection_not_auth_required() {
        assert!(matches!(
            events_status(403).await,
            Err(TokenCostError::CostRequestForbidden)
        ));
    }

    #[tokio::test]
    async fn unauthorized_still_maps_to_auth_required() {
        assert!(matches!(
            events_status(401).await,
            Err(TokenCostError::Provider(ProviderError::AuthRequired))
        ));
    }

    #[tokio::test]
    async fn other_statuses_stay_generic_failures() {
        assert!(matches!(
            events_status(503).await,
            Err(TokenCostError::Provider(ProviderError::Other(_)))
        ));
    }

    /// One event with no cache tokens.
    fn event(
        timestamp_ms: i64,
        model: &str,
        input_tokens: i64,
        output_tokens: i64,
        cost: EventCost,
        charged_cents: Option<f64>,
    ) -> UsageEvent {
        UsageEvent {
            timestamp_ms: Some(timestamp_ms),
            model: Some(model.into()),
            token_usage: Some(EventTokenUsage {
                input_tokens,
                output_tokens,
                cache_write_tokens: 0,
                cache_read_tokens: 0,
                cost,
            }),
            charged_cents,
        }
    }

    #[test]
    fn summarizes_per_model_and_metered() {
        let events = vec![
            event(1, "gpt-5", 10, 5, EventCost::Valid(25.0), Some(10.0)),
            event(2, "claude-4", 1, 1, EventCost::Valid(75.0), Some(40.0)),
        ];
        let report = summarize_events(&events);
        assert!((report.api_rate_usd - 1.0).abs() < 0.001);
        assert_eq!(report.metered_usd, Some(0.5));
        assert_eq!(report.by_model_usd[0].0, "claude-4");
        let windows = report.to_extra_windows();
        assert_eq!(windows.len(), 2);
        assert!(windows[0].window.is_informational);
    }

    #[test]
    fn missing_model_cost_keeps_priced_siblings() {
        let events = vec![
            event(1, "gpt-5", 1, 1, EventCost::Valid(25.0), Some(0.0)),
            event(2, "gpt-5", 1, 1, EventCost::Omitted, Some(0.0)),
        ];
        let report = summarize_events(&events);
        assert!(report.api_rate_usd > 0.25);
        assert_eq!(report.priced_requests, 1);
        assert_eq!(report.estimated_requests, 1);
        assert_eq!(report.unpriced_requests, 0);
    }

    #[test]
    fn invalid_model_cost_latches_and_cannot_revive() {
        let events = vec![
            event(1, "gpt-5", 1, 1, EventCost::Invalid, Some(0.0)),
            event(2, "gpt-5", 1, 1, EventCost::Valid(50.0), Some(0.0)),
        ];
        let report = summarize_events(&events);
        assert_eq!(report.api_rate_usd, 0.0);
        assert!(report.by_model_usd.is_empty());
    }

    #[test]
    fn incomplete_metered_is_none() {
        let events = vec![event(1, "gpt-5", 1, 1, EventCost::Valid(10.0), None)];
        let report = summarize_events(&events);
        assert!(report.metered_usd.is_none());
        assert!((report.api_rate_usd - 0.1).abs() < 0.001);
    }

    #[test]
    fn strict_page_decoder_accepts_literal_and_count_only_empty_results() {
        let empty: UsageEventsPage = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.total_usage_events_count, Some(0));
        assert!(empty.usage_events_display.is_empty());

        let counted: UsageEventsPage =
            serde_json::from_str(r#"{"totalUsageEventsCount":2}"#).unwrap();
        assert_eq!(counted.total_usage_events_count, Some(2));
        assert!(counted.usage_events_display.is_empty());
    }

    #[test]
    fn strict_page_decoder_rejects_error_and_malformed_empty_envelopes() {
        for json in [
            r#"{"error":"temporarily unavailable"}"#,
            r#"{"usageEventsDisplay":null}"#,
            r#"{"usageEventsDisplay":{}}"#,
            r#"{"unknown":null}"#,
            r#"{"totalUsageEventsCount":-1,"usageEventsDisplay":[]}"#,
            r#"{"totalUsageEventsCount":"Infinity","usageEventsDisplay":[]}"#,
            "[]",
            "null",
        ] {
            assert!(
                serde_json::from_str::<UsageEventsPage>(json).is_err(),
                "must reject {json}"
            );
        }
    }

    #[test]
    fn omitted_known_cost_is_estimated_but_unknown_model_stays_unpriced() {
        let timestamp = 1_700_000_000_000;
        let events = vec![
            event(timestamp, "gpt-5", 200, 20, EventCost::Omitted, Some(10.0)),
            event(
                timestamp + 1,
                "fixture-model",
                7,
                0,
                EventCost::Omitted,
                Some(10.0),
            ),
        ];
        let report = summarize_events(&events);
        assert!((report.api_rate_usd - 0.00045).abs() < 1e-9);
        assert_eq!(report.priced_requests, 0);
        assert_eq!(report.estimated_requests, 1);
        assert_eq!(report.unpriced_requests, 1);
        assert_eq!(report.metered_usd, Some(0.20));
    }

    #[test]
    fn cursor_claude_alias_estimate_keeps_cache_buckets_disjoint() {
        let usage = EventTokenUsage {
            input_tokens: 100,
            output_tokens: 50,
            cache_write_tokens: 300,
            cache_read_tokens: 200,
            cost: EventCost::Omitted,
        };
        let cents = estimated_list_price_cents(&usage, "claude-4.5-sonnet", 1_700_000_000_000)
            .expect("known Claude alias price");
        let expected = CostUsagePricing::claude_cost_usd("claude-sonnet-4-5", 100, 200, 300, 50)
            .unwrap()
            * 100.0;
        assert!((cents - expected).abs() < 1e-12);
    }

    #[test]
    fn cursor_claude_alias_long_context_is_priced_at_the_event_time() {
        // Upstream full-context standard pricing cutoff, in milliseconds.
        const CUTOFF_MS: i64 = 1_773_360_000_000;
        let usage = EventTokenUsage {
            input_tokens: 240_000,
            output_tokens: 1_000,
            cache_write_tokens: 0,
            cache_read_tokens: 0,
            cost: EventCost::Omitted,
        };
        // claude-4.6-sonnet resolves to claude-sonnet-4-6: $6/$22.5 per million before the
        // cutoff, $3/$15 from it.
        let tiered = estimated_list_price_cents(&usage, "claude-4.6-sonnet", CUTOFF_MS - 1)
            .expect("dated Cursor Sonnet 4.6 price");
        let standard = estimated_list_price_cents(&usage, "claude-4.6-sonnet", CUTOFF_MS)
            .expect("current Cursor Sonnet 4.6 price");
        assert!((tiered - 146.25).abs() < 1e-9, "{tiered}");
        assert!((standard - 73.5).abs() < 1e-9, "{standard}");
    }

    #[test]
    fn invalid_total_cents_is_never_reestimated() {
        let page: UsageEventsPage = serde_json::from_str(
            r#"{"totalUsageEventsCount":1,"usageEventsDisplay":[{"timestamp":"1700000000000","model":"gpt-5","chargedCents":5,"tokenUsage":{"inputTokens":200,"outputTokens":20,"totalCents":"NaN"}}]}"#,
        )
        .unwrap();
        let report = summarize_events(&page.usage_events_display);
        assert_eq!(report.api_rate_usd, 0.0);
        assert_eq!(report.estimated_requests, 0);
        assert_eq!(report.unpriced_requests, 1);
        assert_eq!(report.metered_usd, Some(0.05));
    }

    #[test]
    fn grok_prices_from_the_xai_catalog_before_bundled_rates() {
        let catalog = r#"{"xai":{"models":{"grok-4.6":{"id":"grok-4.6","cost":{"input":10,"output":20,"cache_read":1}}}}}"#;
        let usage = EventTokenUsage {
            input_tokens: 100,
            output_tokens: 50,
            cache_write_tokens: 0,
            cache_read_tokens: 200,
            cost: EventCost::Omitted,
        };
        let cents = crate::core::with_catalog_json_for_tests(catalog, || {
            estimated_list_price_cents(&usage, "grok-4.6", 1_700_000_000_000)
        })
        .expect("xai catalog price");
        // 100 * $10/M + 200 * $1/M + 50 * $20/M = $0.0022, not the bundled $0.0006.
        assert!((cents - 0.22).abs() < 1e-9, "{cents}");
    }

    #[test]
    fn grok_bundled_rates_switch_tier_at_an_inclusive_200k_prompt() {
        let timestamp = 1_700_000_000_000;
        crate::core::with_catalog_json_for_tests("{}", || {
            // 150k input + 50k cached read = 200k prompt: long tier. Output does not count.
            let long = EventTokenUsage {
                input_tokens: 150_000,
                output_tokens: 1_000,
                cache_write_tokens: 0,
                cache_read_tokens: 50_000,
                cost: EventCost::Omitted,
            };
            let cents = estimated_list_price_cents(&long, "grok-4.6", timestamp)
                .expect("bundled grok long-context price");
            // 150k * $4/M + 50k * $1/M + 1k * $12/M = $0.662
            assert!((cents - 66.2).abs() < 1e-9, "{cents}");

            // 199,999 prompt tokens stays on the base tier: 199,999 * $2/M = $0.399998
            let base = EventTokenUsage {
                input_tokens: 199_999,
                output_tokens: 0,
                cache_write_tokens: 0,
                cache_read_tokens: 0,
                cost: EventCost::Omitted,
            };
            let cents = estimated_list_price_cents(&base, "grok-4.5", timestamp)
                .expect("bundled grok base price");
            assert!((cents - 39.9998).abs() < 1e-9, "{cents}");
        });
    }

    #[test]
    fn composer_bundled_list_prices_price_omitted_cost_but_not_cache_writes() {
        let timestamp = 1_700_000_000_000;
        crate::core::with_catalog_json_for_tests("{}", || {
            let usage = EventTokenUsage {
                input_tokens: 100,
                output_tokens: 50,
                cache_write_tokens: 0,
                cache_read_tokens: 200,
                cost: EventCost::Omitted,
            };
            // 100 * $0.5/M + 200 * $0.2/M + 50 * $2.5/M = $0.000215
            let composer = estimated_list_price_cents(&usage, "composer-2.5", timestamp)
                .expect("composer list price");
            assert!((composer - 0.0215).abs() < 1e-9, "{composer}");

            // 100 * $3/M + 200 * $0.5/M + 50 * $15/M = $0.00115
            let fast = estimated_list_price_cents(&usage, "composer-2.5-fast", timestamp)
                .expect("composer fast list price");
            assert!((fast - 0.115).abs() < 1e-9, "{fast}");

            // Cursor publishes no cache-write rate, so these events stay unpriced.
            let written = EventTokenUsage {
                input_tokens: 100,
                output_tokens: 50,
                cache_write_tokens: 10,
                cache_read_tokens: 200,
                cost: EventCost::Omitted,
            };
            assert!(estimated_list_price_cents(&written, "composer-2.5", timestamp).is_none());
            assert!(estimated_list_price_cents(&written, "grok-4.6", timestamp).is_none());
            // Unknown IDs are not aliased to a listed model.
            assert!(estimated_list_price_cents(&usage, "composer-2", timestamp).is_none());
        });
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use serde_json::{Map, Value};

    /// Models Cursor reports for Grok and Composer plus names no list price
    /// knows. Exact bundled IDs sit next to near misses.
    fn model_strategy() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => Just("grok-4.5".to_string()),
            3 => Just("grok-4.6".to_string()),
            2 => Just("grok-4.7".to_string()),
            2 => (1u8..10).prop_map(|n| format!("grok-9.{n}")),
            1 => (1u8..10).prop_map(|n| format!("grok-{n}")),
            2 => Just("composer-2.5".to_string()),
            2 => Just("composer-2.5-fast".to_string()),
            1 => (0u8..10).prop_map(|n| format!("composer-9.{n}")),
            1 => Just("composer-2".to_string()),
            2 => (0u32..100).prop_map(|n| format!("fixture-model-{n}")),
            1 => Just("unknown".to_string()),
        ]
    }

    /// Which model an optional models.dev `xai` row prices.
    #[derive(Debug, Clone)]
    enum CatalogPick {
        /// A row keyed by the tested model itself.
        Same,
        /// A row keyed by an unrelated generated model.
        Other(String),
    }

    /// One models.dev `cost` block's rates in USD per million tokens.
    #[derive(Debug, Clone)]
    struct CatalogRates {
        input: f64,
        output: f64,
        cache_read: Option<f64>,
        cache_write: Option<f64>,
        over_200k: Option<(f64, f64, Option<f64>, Option<f64>)>,
    }

    fn rate() -> impl Strategy<Value = f64> {
        (0u32..=100_000).prop_map(|v| v as f64 / 100.0)
    }

    fn opt_rate() -> impl Strategy<Value = Option<f64>> {
        prop_oneof![1 => Just(None), 4 => rate().prop_map(Some)]
    }

    fn catalog_rates() -> impl Strategy<Value = CatalogRates> {
        (
            rate(),
            rate(),
            opt_rate(),
            opt_rate(),
            prop::option::of((rate(), rate(), opt_rate(), opt_rate())),
        )
            .prop_map(
                |(input, output, cache_read, cache_write, over_200k)| CatalogRates {
                    input,
                    output,
                    cache_read,
                    cache_write,
                    over_200k,
                },
            )
    }

    /// One generated case: model, optional xai row pick, row rates,
    /// (input, output, cache_write, cache_read) token counts, timestamp ms.
    type Case = (
        String,
        Option<CatalogPick>,
        CatalogRates,
        (i64, i64, i64, i64),
        i64,
    );

    fn case_strategy() -> impl Strategy<Value = Case> {
        (
            model_strategy(),
            prop::option::of(prop_oneof![
                2 => Just(CatalogPick::Same),
                3 => model_strategy().prop_map(CatalogPick::Other),
            ]),
            catalog_rates(),
            (
                0i64..=2_000_000,
                0i64..=2_000_000,
                0i64..=2_000_000,
                0i64..=2_000_000,
            ),
            1_600_000_000_000i64..2_000_000_000_000i64,
        )
    }

    /// A models.dev catalog holding at most one `xai` row, or the empty
    /// catalog when `row` is `None`.
    fn catalog_json(row: Option<(&str, &CatalogRates)>) -> String {
        let Some((name, rates)) = row else {
            return "{}".to_string();
        };
        let mut cost = Map::new();
        cost.insert("input".to_string(), json!(rates.input));
        cost.insert("output".to_string(), json!(rates.output));
        if let Some(rate) = rates.cache_read {
            cost.insert("cache_read".to_string(), json!(rate));
        }
        if let Some(rate) = rates.cache_write {
            cost.insert("cache_write".to_string(), json!(rate));
        }
        if let Some((input, output, cache_read, cache_write)) = rates.over_200k {
            let mut tier = Map::new();
            tier.insert("input".to_string(), json!(input));
            tier.insert("output".to_string(), json!(output));
            if let Some(rate) = cache_read {
                tier.insert("cache_read".to_string(), json!(rate));
            }
            if let Some(rate) = cache_write {
                tier.insert("cache_write".to_string(), json!(rate));
            }
            cost.insert("context_over_200k".to_string(), Value::Object(tier));
        }
        let mut entry = Map::new();
        entry.insert("id".to_string(), json!(name));
        entry.insert("cost".to_string(), Value::Object(cost));
        let mut models = Map::new();
        models.insert(name.to_string(), Value::Object(entry));
        let mut xai = Map::new();
        xai.insert("models".to_string(), Value::Object(models));
        let mut root = Map::new();
        root.insert("xai".to_string(), Value::Object(xai));
        Value::Object(root).to_string()
    }

    /// The documented contract for an omitted-cost event, computed from the
    /// same pricing sources: the models.dev `xai` row prices a `grok-` model
    /// first (its cache-write rate or the input rate covers writes); with no
    /// catalog row the bundled list price applies only when the event wrote
    /// no cache tokens; anything else stays unpriced.
    fn expected_contract(
        model: &str,
        input: i64,
        output: i64,
        cache_write: i64,
        cache_read: i64,
    ) -> Option<f64> {
        let input = u64::try_from(input).ok()?;
        let output = u64::try_from(output).ok()?;
        let cache_write = u64::try_from(cache_write).ok()?;
        let cache_read = u64::try_from(cache_read).ok()?;
        let total = input
            .checked_add(output)?
            .checked_add(cache_write)?
            .checked_add(cache_read)?;
        if total == 0 {
            return None;
        }
        let prompt = input.checked_add(cache_read)?.checked_add(cache_write)?;
        let catalog = if model.starts_with("grok-") {
            list_prices::xai_catalog_pricing(model)
        } else {
            None
        };
        let usd = match catalog {
            Some(pricing) => CostUsagePricing::models_dev_cost_usd(
                &pricing,
                prompt,
                cache_read,
                cache_write,
                output,
            ),
            None if cache_write > 0 => return None,
            None => {
                let pricing = list_prices::bundled_pricing(model)?;
                CostUsagePricing::models_dev_cost_usd(&pricing, prompt, cache_read, 0, output)
            }
        };
        let cents = usd * 100.0;
        cents.is_finite().then_some(cents)
    }

    proptest! {
        /// B012 (0.87.0, upstream #5240/#1274): a usage event Cursor reports
        /// without a cost is priced for `grok-`/`composer-` models from the
        /// models.dev `xai` row or the bundled list price after the Codex and
        /// Claude routes miss; bundled prices have no cache-write rate, so
        /// those events stay unpriced.
        #[test]
        fn omitted_cost_events_follow_catalog_then_bundled_list_prices(
            (model, pick, rates, (input, output, cache_write, cache_read), timestamp) in case_strategy(),
        ) {
            let row = match &pick {
                None => None,
                Some(CatalogPick::Same) => Some(model.as_str()),
                Some(CatalogPick::Other(name)) => Some(name.as_str()),
            };
            let catalog = catalog_json(row.map(|name| (name, &rates)));
            let usage = EventTokenUsage {
                input_tokens: input,
                output_tokens: output,
                cache_write_tokens: cache_write,
                cache_read_tokens: cache_read,
                cost: EventCost::Omitted,
            };
            let (actual, expected) = crate::core::with_catalog_json_for_tests(&catalog, || {
                (
                    estimated_list_price_cents(&usage, &model, timestamp),
                    expected_contract(&model, input, output, cache_write, cache_read),
                )
            });
            let ok = match (actual, expected) {
                (Some(actual), Some(expected)) => (actual - expected).abs() <= 1e-9,
                (None, None) => true,
                _ => false,
            };
            prop_assert!(
                ok,
                "model={} tokens=({},{},{},{}) catalog={}: actual={:?} expected={:?}",
                model, input, output, cache_write, cache_read, catalog, actual, expected
            );
        }

        /// B012 (0.87.0, upstream #5240/#1274): a models.dev `xai` row prices a
        /// `grok-` model even when the event wrote cache tokens, because the
        /// catalog carries a cache-write rate or falls back to the input
        /// rate; only the bundled fallback must stay unpriced.
        #[test]
        fn xai_catalog_row_prices_grok_events_with_cache_writes(
            (model, rates, (input, output, cache_write, cache_read)) in (
                prop_oneof![
                    Just("grok-4.5".to_string()),
                    Just("grok-4.6".to_string()),
                    Just("grok-4.7".to_string()),
                    (1u8..10).prop_map(|n| format!("grok-9.{n}")),
                ],
                catalog_rates(),
                (0i64..=2_000_000, 0i64..=2_000_000, 1i64..=2_000_000, 0i64..=2_000_000),
            ),
        ) {
            let catalog = catalog_json(Some((model.as_str(), &rates)));
            let usage = EventTokenUsage {
                input_tokens: input,
                output_tokens: output,
                cache_write_tokens: cache_write,
                cache_read_tokens: cache_read,
                cost: EventCost::Omitted,
            };
            let (actual, expected) = crate::core::with_catalog_json_for_tests(&catalog, || {
                (
                    estimated_list_price_cents(&usage, &model, 1_700_000_000_000),
                    expected_contract(&model, input, output, cache_write, cache_read),
                )
            });
            let ok = match (actual, expected) {
                (Some(actual), Some(expected)) => (actual - expected).abs() <= 1e-9,
                (None, None) => true,
                _ => false,
            };
            prop_assert!(
                ok,
                "model={} tokens=({},{},{},{}): actual={:?} expected={:?}",
                model, input, output, cache_write, cache_read, actual, expected
            );
        }
    }
}
