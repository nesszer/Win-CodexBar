//! Claude Admin API usage source.
//!
//! Mirrors upstream v0.27's organization cost/messages report path. This is an
//! additive Auto source: if no Admin API key is configured, the provider falls
//! through to OAuth/web/CLI.

use chrono::{DateTime, Duration, Utc};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashMap;

use crate::core::{
    CostSnapshot, FetchContext, ProviderDisplayDetail, ProviderError, ProviderFetchResult,
    RateWindow, UsageSnapshot,
};

const API_BASE: &str = "https://api.anthropic.com";
const COST_REPORT_PATH: &str = "/v1/organizations/cost_report";
const MESSAGES_USAGE_PATH: &str = "/v1/organizations/usage_report/messages";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const WORKSPACE_SECTION_TITLE: &str = "Workspace spend \u{b7} 30d";
const MAX_WORKSPACE_ROWS: usize = 20;

pub struct ClaudeAdminApiFetcher {
    client: Client,
    api_base: String,
}

impl ClaudeAdminApiFetcher {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .unwrap_or_else(|_| Client::new()),
            api_base: API_BASE.to_string(),
        }
    }

    #[cfg(test)]
    pub(super) fn for_test_server(api_base: impl Into<String>) -> Self {
        Self {
            client: Client::builder().no_proxy().build().unwrap(),
            api_base: api_base.into(),
        }
    }

    pub fn has_credentials(&self, ctx: &FetchContext) -> bool {
        Self::api_key(ctx).is_some()
    }

    pub async fn fetch(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        let api_key = Self::api_key(ctx).ok_or(ProviderError::AuthRequired)?;
        let now = Utc::now();
        let start = (now.date_naive() - Duration::days(29))
            .and_hms_opt(0, 0, 0)
            .ok_or_else(|| ProviderError::Parse("Invalid Claude Admin API start date".to_string()))?
            .and_utc();
        let end = (now.date_naive() + Duration::days(1))
            .and_hms_opt(0, 0, 0)
            .ok_or_else(|| ProviderError::Parse("Invalid Claude Admin API end date".to_string()))?
            .and_utc();

        let costs: CostReportResponse = self
            .fetch_json(
                COST_REPORT_PATH,
                &cost_report_query(&start, &end, ctx.optional_details_enabled),
                &api_key,
                "cost_report",
            )
            .await?;
        let messages: MessagesUsageResponse = self
            .fetch_json(
                MESSAGES_USAGE_PATH,
                &[
                    ("starting_at", start.to_rfc3339()),
                    ("ending_at", end.to_rfc3339()),
                    ("bucket_width", "1d".to_string()),
                    ("limit", "31".to_string()),
                    ("group_by[]", "model".to_string()),
                ],
                &api_key,
                "messages",
            )
            .await?;
        Ok(result_from_admin_usage(
            &costs,
            &messages,
            now,
            ctx.optional_details_enabled,
        ))
    }

    fn api_key(ctx: &FetchContext) -> Option<String> {
        for env in ["ANTHROPIC_ADMIN_KEY", "ANTHROPIC_ADMIN_API_KEY"] {
            if let Ok(value) = std::env::var(env)
                && let Some(cleaned) = clean_key(&value)
            {
                return Some(cleaned);
            }
        }
        ctx.api_key.as_deref().and_then(cleaned_admin_api_key)
    }

    async fn fetch_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        api_key: &str,
        label: &str,
    ) -> Result<T, ProviderError> {
        let response = self
            .client
            .get(format!("{}{path}", self.api_base))
            .query(query)
            .header("x-api-key", api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("Accept", "application/json")
            .header("User-Agent", "CodexBar/1.0")
            .send()
            .await?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            return Err(ProviderError::AuthRequired);
        }
        if !response.status().is_success() {
            return Err(ProviderError::Other(format!(
                "Claude Admin API {label} returned status {}",
                response.status()
            )));
        }
        response.json().await.map_err(|e| {
            ProviderError::Parse(format!("Failed to parse Claude Admin API {label}: {e}"))
        })
    }
}

/// Cost report query. Workspace spend only adds a second `group_by[]`; it never
/// costs another request.
fn cost_report_query(
    start: &DateTime<Utc>,
    end: &DateTime<Utc>,
    workspace_spend: bool,
) -> Vec<(&'static str, String)> {
    let mut query = vec![
        ("starting_at", start.to_rfc3339()),
        ("ending_at", end.to_rfc3339()),
        ("bucket_width", "1d".to_string()),
        ("limit", "31".to_string()),
        ("group_by[]", "description".to_string()),
    ];
    if workspace_spend {
        query.push(("group_by[]", "workspace_id".to_string()));
    }
    query
}

fn clean_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// The one rule for recognizing an Anthropic Admin API key supplied as a
/// credential. OAuth paths must never send such a key as a bearer token.
pub(super) fn cleaned_admin_api_key(raw: &str) -> Option<String> {
    clean_key(raw).filter(|key| {
        !crate::core::TokenAccountSupport::is_claude_oauth_token(key)
            && !key
                .get(..10)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("sk-ant-oat"))
            && (key.starts_with("sk-ant-admin") || key.contains("admin"))
    })
}

pub(super) fn is_admin_api_key(raw: &str) -> bool {
    cleaned_admin_api_key(raw).is_some()
}

#[derive(Debug, Deserialize)]
struct CostReportResponse {
    data: Vec<CostBucket>,
}

#[derive(Debug, Deserialize)]
struct CostBucket {
    starting_at: String,
    #[allow(
        dead_code,
        reason = "admin API response fields are deserialized for parsing but not all are read"
    )]
    ending_at: String,
    results: Vec<CostResult>,
}

#[derive(Debug, Deserialize)]
struct CostResult {
    amount: String,
    description: Option<String>,
    cost_type: Option<String>,
    /// Present only when the cost report is grouped by `workspace_id`; null
    /// for the default workspace.
    workspace_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct MessagesUsageResponse {
    data: Vec<MessageBucket>,
}

#[derive(Debug, Deserialize)]
struct MessageBucket {
    starting_at: String,
    #[allow(
        dead_code,
        reason = "admin API response fields are deserialized for parsing but not all are read"
    )]
    ending_at: String,
    results: Vec<MessageResult>,
}

#[derive(Debug, Deserialize)]
struct MessageResult {
    model: Option<String>,
    uncached_input_tokens: Option<i64>,
    cache_read_input_tokens: Option<i64>,
    output_tokens: Option<i64>,
    cache_creation: Option<CacheCreation>,
}

#[derive(Debug, Deserialize)]
struct CacheCreation {
    total_input_tokens: Option<i64>,
}

impl MessageResult {
    fn input_tokens(&self) -> i64 {
        self.uncached_input_tokens.unwrap_or(0)
            + self
                .cache_creation
                .as_ref()
                .and_then(|c| c.total_input_tokens)
                .unwrap_or(0)
            + self.cache_read_input_tokens.unwrap_or(0)
    }
}

fn result_from_admin_usage(
    costs: &CostReportResponse,
    messages: &MessagesUsageResponse,
    now: DateTime<Utc>,
    workspace_spend: bool,
) -> ProviderFetchResult {
    let cost_total: f64 = costs
        .data
        .iter()
        .flat_map(|bucket| &bucket.results)
        .map(|result| usd_from_lowest_unit(&result.amount))
        .sum();
    let input_tokens: i64 = messages
        .data
        .iter()
        .flat_map(|bucket| &bucket.results)
        .map(MessageResult::input_tokens)
        .sum();
    let output_tokens: i64 = messages
        .data
        .iter()
        .flat_map(|bucket| &bucket.results)
        .map(|r| r.output_tokens.unwrap_or(0))
        .sum();
    let total_tokens = input_tokens + output_tokens;
    let start = costs
        .data
        .first()
        .and_then(|b| DateTime::parse_from_rfc3339(&b.starting_at).ok())
        .or_else(|| {
            messages
                .data
                .first()
                .and_then(|b| DateTime::parse_from_rfc3339(&b.starting_at).ok())
        })
        .map(|dt| dt.with_timezone(&Utc));

    let mut usage = UsageSnapshot::new(RateWindow::with_details(
        0.0,
        None,
        start,
        Some(format!("${cost_total:.2} over last 30 days")),
    ))
    .with_secondary(RateWindow::with_details(
        0.0,
        None,
        None,
        Some(format!("{total_tokens} tokens")),
    ))
    .with_extra_rate_window(
        "input-tokens",
        "Input tokens",
        RateWindow::with_details(0.0, None, None, Some(format!("{input_tokens}"))),
    )
    .with_extra_rate_window(
        "output-tokens",
        "Output tokens",
        RateWindow::with_details(0.0, None, None, Some(format!("{output_tokens}"))),
    )
    .with_login_method("Admin API");
    usage.updated_at = now;

    let top_models = ranked_totals(
        messages.data.iter().flat_map(|bucket| &bucket.results),
        |result| result.model.as_deref(),
        "Claude API",
        |result| result.input_tokens() + result.output_tokens.unwrap_or(0),
        |a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)),
    );
    for (idx, (model, tokens)) in top_models.into_iter().take(3).enumerate() {
        usage = usage.with_extra_rate_window(
            format!("model-{idx}"),
            format!("Model: {model}"),
            RateWindow::with_details(0.0, None, None, Some(format!("{tokens} tokens"))),
        );
    }

    let top_items = ranked_totals(
        costs.data.iter().flat_map(|bucket| &bucket.results),
        |result| {
            result
                .description
                .as_deref()
                .or(result.cost_type.as_deref())
        },
        "Claude API",
        |result| usd_from_lowest_unit(&result.amount),
        |a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)),
    );
    for (idx, (item, cost)) in top_items.into_iter().take(3).enumerate() {
        usage = usage.with_extra_rate_window(
            format!("cost-{idx}"),
            format!("Cost: {item}"),
            RateWindow::with_details(0.0, None, None, Some(format!("${cost:.2}"))),
        );
    }

    let mut result = ProviderFetchResult::new(usage, "admin-api").with_cost(CostSnapshot::new(
        cost_total,
        "USD",
        "Last 30 days",
    ));
    if workspace_spend {
        result = result.with_display_details(workspace_spend_rows(costs));
    }
    result
}

/// Per-workspace spend over the same buckets as the organization total. Shown
/// only when the report spans more than one workspace; a single workspace adds
/// nothing over the organization view.
fn workspace_spend_rows(costs: &CostReportResponse) -> Vec<ProviderDisplayDetail> {
    let ranked = ranked_totals(
        costs.data.iter().flat_map(|bucket| &bucket.results),
        |result| result.workspace_id.as_deref(),
        "Default",
        |result| usd_from_lowest_unit(&result.amount),
        |a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)),
    );
    if ranked.len() < 2 {
        return Vec::new();
    }
    ranked
        .into_iter()
        .take(MAX_WORKSPACE_ROWS)
        .enumerate()
        .filter_map(|(index, (name, spend))| {
            ProviderDisplayDetail::new(
                format!("claude-workspace-{index}"),
                name,
                format!("${spend:.2}"),
            )?
            .with_section_title(WORKSPACE_SECTION_TITLE)
        })
        .collect()
}

/// Sums `value` per trimmed, non-empty `name` (else `fallback`), sorted by `order`.
fn ranked_totals<'a, R: 'a, V: Copy + Default + std::ops::AddAssign>(
    rows: impl Iterator<Item = &'a R>,
    name: impl Fn(&'a R) -> Option<&'a str>,
    fallback: &str,
    value: impl Fn(&R) -> V,
    order: impl FnMut(&(String, V), &(String, V)) -> std::cmp::Ordering,
) -> Vec<(String, V)> {
    let mut totals: HashMap<String, V> = HashMap::new();
    for row in rows {
        let key = name(row)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback);
        *totals.entry(key.to_string()).or_default() += value(row);
    }
    let mut ranked: Vec<_> = totals.into_iter().collect();
    ranked.sort_by(order);
    ranked
}

fn usd_from_lowest_unit(raw: &str) -> f64 {
    raw.parse::<f64>().unwrap_or(0.0) / 100.0
}

#[cfg(test)]
#[path = "admin_api_tests.rs"]
mod tests;
