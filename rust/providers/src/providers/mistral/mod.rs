//! Mistral provider implementation
//!
//! Fetches monthly spend from the Mistral admin billing API using browser
//! cookies or a manual Cookie header, and allowances from the billing budget
//! API with an API key.

use async_trait::async_trait;
use chrono::{DateTime, Datelike, TimeZone, Utc};
use reqwest::Client;
use serde::Deserialize;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

mod budget_api;
mod pricing;
mod subscription;
mod token_math;

use pricing::{MistralPrice, PriceIndex};
use subscription::{SubscriptionBudget, SubscriptionBudgets};

use crate::browser::session_scan::{BrowserCookieStore, SystemCookieStore};
use crate::core::{
    CostSnapshot, FetchContext, NamedRateWindow, Provider, ProviderError, ProviderFetchResult,
    ProviderId, RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::BrowserCookieSessions;

const BASE_URL: &str = "https://admin.mistral.ai";
const COOKIE_DOMAINS: [&str; 3] = ["admin.mistral.ai", "mistral.ai", "auth.mistral.ai"];
/// Mistral answers a missing or expired `ory_session_*` cookie with a
/// redirect to this login flow (upstream #5002).
const LOGIN_HOST: &str = "auth.mistral.ai";
const LOGIN_PATH: &str = "/self-service/login";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const CLIENT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// Optional subscription-page enrichment joins on a fast deadline so a slow
/// `/subscription` render can never stall the refresh; degraded enrichment is
/// logged and skipped, never fatal.
const SUBSCRIPTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);
/// Extra rate window holding the Vibe monthly plan allowance. The Monthly Plan
/// menu bar metric selects it (upstream 0.70.0 #4072).
pub const MONTHLY_PLAN_WINDOW_ID: &str = "mistral-monthly-plan";
/// Picker label for the primary lane, the included API allowance (upstream
/// `menuBarLayoutPrimaryLabel`).
const INCLUDED_API_LABEL: &str = "Included API";
const MONTHLY_PLAN_LABEL: &str = "Monthly Plan";

#[derive(Debug, Deserialize)]
struct BillingResponse {
    completion: Option<ModelUsageCategory>,
    /// Le Chat consumption; counted like `completion`.
    chat: Option<ModelUsageCategory>,
    /// Vibe Code consumption; its `completion` counts like API completions.
    #[serde(rename = "vibe_code")]
    vibe_code: Option<VibeCodeCategory>,
    ocr: Option<ModelUsageCategory>,
    connectors: Option<ModelUsageCategory>,
    audio: Option<ModelUsageCategory>,
    #[serde(rename = "libraries_api")]
    libraries_api: Option<LibrariesUsageCategory>,
    #[serde(rename = "fine_tuning")]
    fine_tuning: Option<FineTuningCategory>,
    #[serde(rename = "start_date")]
    start_date: Option<String>,
    #[serde(rename = "end_date")]
    end_date: Option<String>,
    currency: Option<String>,
    #[serde(rename = "currency_symbol")]
    currency_symbol: Option<String>,
    prices: Option<Vec<MistralPrice>>,
}

#[derive(Debug, Deserialize)]
struct ModelUsageCategory {
    models: Option<HashMap<String, ModelUsageData>>,
}

#[derive(Debug, Deserialize)]
struct VibeCodeCategory {
    completion: Option<ModelUsageCategory>,
}

#[derive(Debug, Deserialize)]
struct LibrariesUsageCategory {
    pages: Option<ModelUsageCategory>,
    tokens: Option<ModelUsageCategory>,
}

#[derive(Debug, Deserialize)]
struct FineTuningCategory {
    training: Option<HashMap<String, ModelUsageData>>,
    storage: Option<HashMap<String, ModelUsageData>>,
}

#[derive(Debug, Deserialize)]
struct ModelUsageData {
    input: Option<Vec<UsageEntry>>,
    output: Option<Vec<UsageEntry>>,
    cached: Option<Vec<UsageEntry>>,
}

#[derive(Debug, Deserialize)]
struct UsageEntry {
    #[serde(rename = "event_type")]
    event_type: Option<String>,
    #[serde(rename = "billing_metric")]
    billing_metric: Option<String>,
    #[serde(rename = "billing_group")]
    billing_group: Option<String>,
    #[serde(rename = "api_zone")]
    api_zone: Option<String>,
    #[serde(rename = "service_tier")]
    service_tier: Option<String>,
    value: Option<i64>,
    #[serde(rename = "value_paid")]
    value_paid: Option<i64>,
}

#[derive(Debug)]
struct MistralUsageSummary {
    total_cost: f64,
    currency: String,
    currency_symbol: String,
    total_input_tokens: i64,
    total_output_tokens: i64,
    total_cached_tokens: i64,
    model_count: usize,
    end_date: Option<DateTime<Utc>>,
}

pub struct MistralProvider {
    client: Client,
    api_client: Option<Client>,
    base_url: String,
    api_url: String,
    api_key_lookup: budget_api::KeyLookup,
}

#[derive(Debug, Default)]
struct TokenCounts {
    input: i64,
    output: i64,
    cached: i64,
}

#[derive(Clone, Copy)]
enum TokenKind {
    Input,
    Output,
    Cached,
}

#[derive(Clone, Copy)]
enum AggregationMode {
    CostOnly,
    CostAndTokens,
}

enum ModelAggregation {
    Cost(f64),
    CostAndTokens { tokens: TokenCounts, cost: f64 },
}

impl TokenCounts {
    fn add_lane(&mut self, units: i64, kind: TokenKind) -> Result<(), ProviderError> {
        let lane = match kind {
            TokenKind::Input => &mut self.input,
            TokenKind::Output => &mut self.output,
            TokenKind::Cached => &mut self.cached,
        };
        *lane = lane.checked_add(units).ok_or_else(|| {
            ProviderError::Parse("Mistral token count exceeds supported range".into())
        })?;
        Ok(())
    }

    fn add(&mut self, other: &Self) -> Result<(), ProviderError> {
        self.add_lane(other.input, TokenKind::Input)?;
        self.add_lane(other.output, TokenKind::Output)?;
        self.add_lane(other.cached, TokenKind::Cached)
    }

    fn total(&self) -> Result<i64, ProviderError> {
        token_math::checked_total(self.input, self.cached, self.output).ok_or_else(|| {
            ProviderError::Parse("Mistral token count exceeds supported range".into())
        })
    }
}

impl MistralProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(CLIENT_TIMEOUT)
                .build()
                .unwrap_or_else(|_| Client::new()),
            api_client: budget_api::api_client(),
            base_url: BASE_URL.to_string(),
            api_url: budget_api::API_URL.to_string(),
            api_key_lookup: budget_api::default_key_lookup,
        }
    }

    #[cfg(test)]
    fn with_endpoints(
        base_url: &str,
        api_url: &str,
        api_key_lookup: budget_api::KeyLookup,
    ) -> Self {
        Self {
            base_url: base_url.to_string(),
            api_url: api_url.to_string(),
            api_key_lookup,
            ..Self::new()
        }
    }

    fn csrf_from_cookie_header(cookie_header: &str) -> Option<&str> {
        cookie_header.split(';').find_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            (name == "csrftoken").then_some(value.trim())
        })
    }

    async fn fetch_with_cookies(
        &self,
        cookie_header: &str,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let now = Utc::now();
        let url = format!(
            "{}/api/billing/v2/usage?month={}&year={}",
            self.base_url,
            now.month(),
            now.year()
        );

        let mut request = self
            .client
            .get(url)
            .header("Accept", "*/*")
            .header("Cookie", cookie_header)
            .header("Origin", self.base_url.as_str())
            .header("Referer", "https://admin.mistral.ai/organization/usage")
            .header("User-Agent", USER_AGENT);

        if let Some(csrf) = Self::csrf_from_cookie_header(cookie_header) {
            request = request.header("X-CSRFTOKEN", csrf);
        }

        let response = request.send().await?;
        let status = response.status();
        if !status.is_success() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let response_url = response.url().clone();
            let body = response.text().await.unwrap_or_default();
            return Err(Self::billing_error(
                status,
                location.as_deref(),
                &response_url,
                &body,
            ));
        }

        let body = response.text().await?;
        let billing: BillingResponse = serde_json::from_str(&body)
            .map_err(|e| ProviderError::Parse(format!("Failed to parse Mistral usage: {e}")))?;

        let summary = Self::summarize_billing(billing)?;
        let budgets = match self.fetch_subscription_budgets(cookie_header).await {
            Ok(budgets) => Some(budgets),
            Err(error) => {
                tracing::debug!(error = %error, "Mistral subscription allowance enrichment unavailable");
                None
            }
        };
        Ok(Self::build_result(summary, budgets))
    }

    /// A pasted Cookie header is the only session tried; browsers are read
    /// only without one.
    async fn fetch_web<S, F, Fut>(
        ctx: &FetchContext,
        store: S,
        mut fetch: F,
    ) -> Result<ProviderFetchResult, ProviderError>
    where
        S: BrowserCookieStore,
        F: FnMut(String) -> Fut,
        Fut: Future<Output = Result<ProviderFetchResult, ProviderError>>,
    {
        if let Some(header) = &ctx.manual_cookie_header {
            return fetch(header.clone()).await;
        }
        let sessions = crate::providers::browser_cookie_sessions_from(store, ctx, &COOKIE_DOMAINS);
        Self::fetch_browser_sessions(sessions, fetch).await
    }

    /// Try each browser session in order (upstream #5002). Browsers without an
    /// `ory_session_*` cookie hold no login and are skipped. One browser
    /// yields a header per cookie domain, often carrying the same session, so
    /// a session already rejected in this refresh is removed from later
    /// headers, and a header left with no new session is not sent. Only a rejected session (`AuthRequired`: 401/403 or a login
    /// redirect) moves on; any other failure stops the search. When every
    /// session is rejected, the rejection is reported.
    async fn fetch_browser_sessions<S, F, Fut>(
        mut sessions: BrowserCookieSessions<S>,
        mut fetch: F,
    ) -> Result<ProviderFetchResult, ProviderError>
    where
        S: BrowserCookieStore,
        F: FnMut(String) -> Fut,
        Fut: Future<Output = Result<ProviderFetchResult, ProviderError>>,
    {
        let mut rejected: Vec<String> = Vec::new();
        for header in sessions.by_ref() {
            let cookies: Vec<&str> = header
                .split(';')
                .map(str::trim)
                .filter(|cookie| !cookie.is_empty() && !rejected.iter().any(|seen| seen == cookie))
                .collect();
            let new_sessions: Vec<String> = cookies
                .iter()
                .filter(|cookie| cookie.starts_with("ory_session_"))
                .map(|cookie| (*cookie).to_owned())
                .collect();
            if new_sessions.is_empty() {
                continue;
            }
            match fetch(cookies.join("; ")).await {
                Err(ProviderError::AuthRequired) => rejected.extend(new_sessions),
                result => return result,
            }
        }
        Err(if rejected.is_empty() {
            sessions.exhaustion_error()
        } else {
            ProviderError::AuthRequired
        })
    }

    /// The shared client stops cross-origin redirects, so a redirect to the
    /// login host arrives here as a 3xx and means the session is invalid.
    fn is_login_redirect(
        status: reqwest::StatusCode,
        location: Option<&str>,
        response_url: &reqwest::Url,
    ) -> bool {
        if !status.is_redirection() {
            return false;
        }
        let Some(target) = location.and_then(|location| response_url.join(location).ok()) else {
            return false;
        };
        target.scheme() == "https"
            && target.host_str() == Some(LOGIN_HOST)
            && target
                .path()
                .strip_prefix(LOGIN_PATH)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    fn billing_error(
        status: reqwest::StatusCode,
        location: Option<&str>,
        response_url: &reqwest::Url,
        body: &str,
    ) -> ProviderError {
        if status.as_u16() == 401
            || status.as_u16() == 403
            || Self::is_login_redirect(status, location, response_url)
        {
            return ProviderError::AuthRequired;
        }
        ProviderError::Other(format!(
            "Mistral API returned {}: {}",
            status,
            body.chars().take(200).collect::<String>()
        ))
    }

    async fn fetch_subscription_budgets(
        &self,
        cookie_header: &str,
    ) -> Result<SubscriptionBudgets, ProviderError> {
        let response = self
            .client
            .get(format!("{}/subscription", self.base_url))
            .timeout(SUBSCRIPTION_TIMEOUT)
            .header("Accept", "text/html")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Cookie", cookie_header)
            .header("Referer", format!("{}/subscription", self.base_url))
            .header("User-Agent", USER_AGENT)
            .send()
            .await?;
        let status = response.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(ProviderError::AuthRequired);
        }
        if !status.is_success() {
            return Err(ProviderError::Other(format!(
                "Mistral subscription API returned {status}"
            )));
        }
        let final_url = response.url();
        if final_url.scheme() != "https" || final_url.host_str() != Some("admin.mistral.ai") {
            return Err(ProviderError::Parse(
                "Mistral subscription response came from an unexpected host".into(),
            ));
        }
        let body = response.text().await?;
        subscription::parse(&body).map_err(ProviderError::Parse)
    }

    fn summarize_billing(billing: BillingResponse) -> Result<MistralUsageSummary, ProviderError> {
        let prices = PriceIndex::new(billing.prices.unwrap_or_default());
        let mut total_cost = 0.0;
        let mut total_tokens = TokenCounts::default();
        let mut model_count = 0;

        // API, Le Chat, and Vibe Code completions share consumed-token and
        // billed-cost accounting.
        let token_categories = [
            billing.completion,
            billing.chat,
            billing.vibe_code.and_then(|vibe| vibe.completion),
        ];
        for models in token_categories
            .into_iter()
            .flatten()
            .filter_map(|category| category.models)
        {
            model_count += models.len();
            for data in models.values() {
                match Self::aggregate_model(data, &prices, AggregationMode::CostAndTokens)? {
                    ModelAggregation::CostAndTokens { tokens, cost } => {
                        total_tokens.add(&tokens)?;
                        Self::accumulate_finite_cost(cost, &mut total_cost);
                    }
                    ModelAggregation::Cost(_) => {
                        unreachable!("token mode returned cost-only result")
                    }
                }
            }
        }

        for category in [billing.ocr, billing.connectors, billing.audio]
            .into_iter()
            .flatten()
        {
            if let Some(models) = category.models {
                for data in models.values() {
                    Self::accumulate_finite_cost(
                        Self::aggregate_cost(data, &prices)?,
                        &mut total_cost,
                    );
                }
            }
        }

        if let Some(libraries) = billing.libraries_api {
            for category in [libraries.pages, libraries.tokens].into_iter().flatten() {
                if let Some(models) = category.models {
                    for data in models.values() {
                        Self::accumulate_finite_cost(
                            Self::aggregate_cost(data, &prices)?,
                            &mut total_cost,
                        );
                    }
                }
            }
        }

        if let Some(fine_tuning) = billing.fine_tuning {
            for models in [fine_tuning.training, fine_tuning.storage]
                .into_iter()
                .flatten()
            {
                for data in models.values() {
                    Self::accumulate_finite_cost(
                        Self::aggregate_cost(data, &prices)?,
                        &mut total_cost,
                    );
                }
            }
        }

        let _ = billing.start_date;

        total_tokens.total()?;

        Ok(MistralUsageSummary {
            total_cost,
            currency: billing.currency.unwrap_or_else(|| "EUR".to_string()),
            currency_symbol: billing.currency_symbol.unwrap_or_else(|| "€".to_string()),
            total_input_tokens: total_tokens.input,
            total_output_tokens: total_tokens.output,
            total_cached_tokens: total_tokens.cached,
            model_count,
            end_date: billing.end_date.as_deref().and_then(Self::parse_date),
        })
    }

    fn build_result(
        summary: MistralUsageSummary,
        budgets: Option<SubscriptionBudgets>,
    ) -> ProviderFetchResult {
        let reset_date = summary.end_date.map(|dt| dt + chrono::Duration::seconds(1));
        let cost_description = if summary.total_cost > 0.0 {
            format!(
                "{}{:.4} this month",
                summary.currency_symbol, summary.total_cost
            )
        } else {
            "No usage this month".to_string()
        };

        // The description carries spend amounts, not reset wording.
        let primary = RateWindow::with_details(0.0, None, reset_date, Some(cost_description))
            .with_description_as_detail();
        let mut usage = UsageSnapshot::new(primary);
        if summary.model_count > 0 {
            usage = usage.with_login_method(format!("{} model(s)", summary.model_count));
        }

        let mut cost = CostSnapshot::new(summary.total_cost, summary.currency, "Monthly");
        cost = cost.with_currency_symbol(summary.currency_symbol);
        if let Some(reset) = reset_date {
            cost = cost.with_resets_at(reset);
        }

        let token_detail = format!(
            "{} input / {} output / {} cached tokens",
            summary.total_input_tokens, summary.total_output_tokens, summary.total_cached_tokens
        );
        usage.primary.reset_description = Some(format!(
            "{} • {}",
            usage.primary.reset_description.clone().unwrap_or_default(),
            token_detail
        ));

        if let Some(budgets) = budgets {
            Self::attach_budgets(&mut usage, budgets);
        }

        ProviderFetchResult::new(usage, "web").with_cost(cost)
    }

    /// The included API allowance becomes the primary window and the Vibe plan
    /// the extra window. Shared by the web lane and the API-key lane.
    fn attach_budgets(usage: &mut UsageSnapshot, budgets: SubscriptionBudgets) {
        if let Some(api) = budgets.api {
            usage.primary = Self::budget_window(&api);
            usage.primary_label = Some(INCLUDED_API_LABEL.to_string());
        }
        if let Some(vibe) = budgets.vibe {
            usage.extra_rate_windows.push(NamedRateWindow::new(
                MONTHLY_PLAN_WINDOW_ID,
                MONTHLY_PLAN_LABEL,
                Self::budget_window(&vibe),
            ));
        }
    }

    fn budget_window(budget: &SubscriptionBudget) -> RateWindow {
        let used = budget.used_amount();
        let remaining = budget.remaining_amount();
        let description = format!(
            "{used:.2} {currency} / {limit:.2} {currency} · {remaining:.2} {currency} remaining",
            currency = budget.currency,
            limit = budget.limit,
        );
        RateWindow::with_details(
            budget.used_percent,
            None,
            budget.resets_at,
            Some(description),
        )
        .with_description_as_detail()
    }

    fn aggregate_model(
        data: &ModelUsageData,
        prices: &PriceIndex,
        mode: AggregationMode,
    ) -> Result<ModelAggregation, ProviderError> {
        let mut tokens = TokenCounts::default();
        let mut cost = 0.0;
        for (kind, entries) in [
            (TokenKind::Input, data.input.as_deref()),
            (TokenKind::Output, data.output.as_deref()),
            (TokenKind::Cached, data.cached.as_deref()),
        ] {
            for entry in entries.unwrap_or_default() {
                // Tokens count consumed units (plan-covered usage included);
                // spend counts only billed units.
                if matches!(mode, AggregationMode::CostAndTokens) {
                    tokens.add_lane(entry.value.or(entry.value_paid).unwrap_or(0), kind)?;
                }
                // Upstream 0.70.0 (#4076): priced by event type, API zone and
                // service tier, not by metric and group alone.
                if let Some(unit_price) = prices.unit_price(entry) {
                    let billed_units = entry.value_paid.or(entry.value).unwrap_or(0);
                    Self::accumulate_finite_cost(billed_units as f64 * unit_price, &mut cost);
                }
            }
        }
        Ok(match mode {
            AggregationMode::CostOnly => ModelAggregation::Cost(cost),
            AggregationMode::CostAndTokens => ModelAggregation::CostAndTokens { tokens, cost },
        })
    }

    fn aggregate_cost(data: &ModelUsageData, prices: &PriceIndex) -> Result<f64, ProviderError> {
        match Self::aggregate_model(data, prices, AggregationMode::CostOnly)? {
            ModelAggregation::Cost(cost) => Ok(cost),
            ModelAggregation::CostAndTokens { .. } => {
                unreachable!("cost mode returned token-bearing result")
            }
        }
    }

    fn accumulate_finite_cost(cost: f64, total: &mut f64) {
        if cost.is_finite() {
            let updated = *total + cost;
            if updated.is_finite() {
                *total = updated;
            }
        }
    }

    fn parse_date(value: &str) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(value)
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
            .or_else(|| {
                chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d")
                    .ok()
                    .and_then(|date| date.and_hms_opt(0, 0, 0))
                    .map(|naive| Utc.from_utc_datetime(&naive))
            })
    }
}

impl MistralProvider {
    async fn fetch_web_lane<S: BrowserCookieStore>(
        &self,
        ctx: &FetchContext,
        store: S,
    ) -> Result<ProviderFetchResult, ProviderError> {
        Self::fetch_web(ctx, store, |header| async move {
            self.fetch_with_cookies(&header).await
        })
        .await
    }

    async fn fetch_api_lane(
        &self,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        budget_api::fetch(
            self.api_client.as_ref(),
            &self.api_url,
            self.api_key_lookup,
            ctx,
        )
        .await
    }

    /// Auto tries the web lane first. A failed web lane falls back to the API
    /// key when one is configured; a rejected key reports its own error,
    /// otherwise the web error is kept. Cookies Off skips the web lane. A
    /// selected cookie account never falls back to the key, which may belong
    /// to another organization (upstream #5804), and neither does a context
    /// whose account rules were not applied (`key_lane_allowed`).
    async fn fetch_lanes<S: BrowserCookieStore>(
        &self,
        ctx: &FetchContext,
        store: S,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let cookies_off = ctx.manual_cookie_missing;
        let account_selected = ctx.token_account_isolated || ctx.token_account_kind.is_some();
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web
                if cookies_off && (account_selected || ctx.source_mode == SourceMode::Web) =>
            {
                Err(ProviderError::NoCookies)
            }
            SourceMode::Web => self.fetch_web_lane(ctx, store).await,
            SourceMode::OAuth if account_selected => {
                Err(ProviderError::Other(budget_api::COOKIE_ACCOUNT.into()))
            }
            SourceMode::OAuth if !ctx.key_lane_allowed => {
                Err(ProviderError::Other(budget_api::KEY_NOT_ALLOWED.into()))
            }
            SourceMode::Auto if cookies_off && !ctx.key_lane_allowed => {
                Err(ProviderError::NoCookies)
            }
            SourceMode::OAuth => self.fetch_api_lane(ctx).await,
            SourceMode::Auto if cookies_off => self.fetch_api_lane(ctx).await,
            SourceMode::Auto => {
                let web_error = match self.fetch_web_lane(ctx, store).await {
                    Ok(result) => return Ok(result),
                    Err(error) => error,
                };
                if account_selected
                    || !ctx.key_lane_allowed
                    || budget_api::configured_key(self.api_key_lookup, ctx).is_none()
                {
                    return Err(web_error);
                }
                match self.fetch_api_lane(ctx).await {
                    Err(error) if !budget_api::is_rejected_key(&error) => Err(web_error),
                    result => result,
                }
            }
            SourceMode::Cli => Err(ProviderError::UnsupportedSource(SourceMode::Cli)),
        }
    }
}

impl Default for MistralProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for MistralProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Mistral
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        self.fetch_lanes(ctx, SystemCookieStore).await
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web, SourceMode::OAuth]
    }

    /// A manual cookie scopes the web lane; Auto keeps its API-key fallback.
    fn manual_cookie_keeps_usage_source(&self) -> bool {
        true
    }

    fn cookies_off_keeps_key_lane(&self) -> bool {
        true
    }

    /// The browser session loop in `fetch_usage` needs every browser, not a
    /// first-browser header resolved by the shell.
    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }

    fn monthly_plan_window_id(&self) -> Option<&'static str> {
        Some(MONTHLY_PLAN_WINDOW_ID)
    }

    fn menu_bar_primary_label(&self) -> Option<&'static str> {
        Some(INCLUDED_API_LABEL)
    }

    fn detect_version(&self) -> Option<String> {
        detect_vibe_version()
    }
}

/// Search directories for the Vibe CLI: absolute PATH entries, then `~/.local/bin`.
fn vibe_search_dirs(path_var: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = path_var
        .map(crate::host::helper_lookup::absolute_path_entries)
        .unwrap_or_default();
    if let Some(home) = home {
        let local_bin = home.join(".local").join("bin");
        if !dirs.contains(&local_bin) {
            dirs.push(local_bin);
        }
    }
    dirs
}

/// First `vibe` binary in the ordered directories.
fn find_vibe_in_dirs(dirs: &[PathBuf]) -> Option<PathBuf> {
    let joined = std::env::join_paths(dirs).ok()?;
    crate::host::helper_lookup::find_helper_in("vibe", Some(joined.as_os_str()))
}

/// Accept only `vibe <major>.<minor>.<patch>` on the first output line.
fn parse_vibe_version(output: &str) -> Option<String> {
    let line = output.lines().next()?.trim();
    let rest = line.strip_prefix("vibe ")?;
    let mut parts = rest.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    let patch = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if [major, minor, patch]
        .iter()
        .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        Some(line.to_string())
    } else {
        None
    }
}

fn detect_vibe_version() -> Option<String> {
    let path_var = std::env::var_os("PATH");
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let dirs = vibe_search_dirs(path_var.as_deref(), home.as_deref());
    let binary = find_vibe_in_dirs(&dirs)?;
    let mut command = std::process::Command::new(binary);
    command.args(["--version"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_vibe_version(&stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::detection::BrowserType;
    use crate::browser::session_scan::BrowserCookieScan;
    use crate::browser::session_scan::test_support::FakeCookieStore;
    use crate::providers::build_fetch_context;
    use crate::settings::{ApiKeys, ManualCookies, Settings};
    use std::cell::RefCell;

    #[test]
    fn parses_mistral_billing_cost() {
        let billing: BillingResponse = serde_json::from_value(serde_json::json!({
            "currency": "EUR",
            "currency_symbol": "€",
            "end_date": "2026-04-30T00:00:00Z",
            "prices": [
                { "billing_metric": "mistral-large-2411", "billing_group": "input", "price": "0.000002" },
                { "billing_metric": "mistral-large-2411", "billing_group": "output", "price": "0.000006" }
            ],
            "completion": {
                "models": {
                    "mistral-large-latest::mistral-large-2411": {
                        "input": [
                            { "billing_metric": "mistral-large-2411", "billing_group": "input", "value": 1000, "value_paid": 1000 }
                        ],
                        "output": [
                            { "billing_metric": "mistral-large-2411", "billing_group": "output", "value": 500, "value_paid": 500 }
                        ]
                    }
                }
            }
        }))
        .unwrap();

        let summary = MistralProvider::summarize_billing(billing).unwrap();
        assert!((summary.total_cost - 0.005).abs() < 0.000001);
        assert_eq!(summary.model_count, 1);

        let result = MistralProvider::build_result(summary, None);
        assert_eq!(
            result.cost.as_ref().map(|c| c.currency_code.as_str()),
            Some("EUR")
        );
        assert!(
            result
                .usage
                .primary
                .reset_description
                .as_deref()
                .unwrap_or_default()
                .contains("1000 input / 500 output")
        );
    }

    #[test]
    fn attaches_subscription_allowances_without_replacing_billing_cost() {
        let summary = MistralUsageSummary {
            total_cost: 12.5,
            currency: "EUR".to_string(),
            currency_symbol: "€".to_string(),
            total_input_tokens: 100,
            total_output_tokens: 50,
            total_cached_tokens: 0,
            model_count: 1,
            end_date: None,
        };
        let result = MistralProvider::build_result(
            summary,
            Some(SubscriptionBudgets {
                api: Some(SubscriptionBudget {
                    used_percent: 25.0,
                    limit: 100.0,
                    currency: "USD".to_string(),
                    resets_at: None,
                }),
                vibe: Some(SubscriptionBudget {
                    used_percent: 50.0,
                    limit: 20.0,
                    currency: "EUR".to_string(),
                    resets_at: None,
                }),
            }),
        );

        assert_eq!(result.usage.primary.used_percent, 25.0);
        assert_eq!(result.usage.primary_label.as_deref(), Some("Included API"));
        assert_eq!(result.usage.extra_rate_windows.len(), 1);
        assert_eq!(
            result.usage.extra_rate_windows[0].id,
            "mistral-monthly-plan"
        );
        assert_eq!(result.cost.as_ref().map(|cost| cost.used), Some(12.5));
        assert!(result.usage.primary.description_is_detail);
        assert!(
            result.usage.extra_rate_windows[0]
                .window
                .description_is_detail
        );
        assert_eq!(
            result.usage.extra_rate_windows[0]
                .window
                .reset_description
                .as_deref(),
            Some("10.00 EUR / 20.00 EUR · 10.00 EUR remaining")
        );
    }

    const LOGIN_LOCATION: &str = "https://auth.mistral.ai/self-service/login/browser?return_to=https%3A%2F%2Fadmin.mistral.ai%2Fapi";

    fn billing_error(status: u16, location: Option<&str>) -> ProviderError {
        let url =
            reqwest::Url::parse("https://admin.mistral.ai/api/billing/v2/usage?month=12&year=2026")
                .unwrap();
        MistralProvider::billing_error(
            reqwest::StatusCode::from_u16(status).unwrap(),
            location,
            &url,
            "boom",
        )
    }

    #[test]
    fn login_redirect_from_billing_usage_is_auth_required() {
        for status in [301, 302, 303, 307, 308] {
            let error = billing_error(status, Some(LOGIN_LOCATION));
            assert!(
                matches!(error, ProviderError::AuthRequired),
                "{status}: {error}"
            );
        }
    }

    #[test]
    fn rejected_session_status_is_auth_required() {
        for status in [401, 403] {
            assert!(matches!(
                billing_error(status, None),
                ProviderError::AuthRequired
            ));
        }
    }

    #[test]
    fn other_redirects_and_server_errors_stay_api_errors() {
        for location in [
            None,
            Some(""),
            Some("not a url \u{0}"),
            Some("/organization/usage"),
            Some("https://admin.mistral.ai/self-service/login/browser"),
            Some("https://auth.mistral.ai/self-service/registration/browser"),
            Some("https://auth.mistral.ai/self-service/loginx"),
            Some("http://auth.mistral.ai/self-service/login/browser"),
            Some("https://auth.mistral.ai.example.com/self-service/login/browser"),
        ] {
            assert_eq!(
                billing_error(302, location).to_string(),
                "Mistral API returned 302 Found: boom",
                "{location:?}"
            );
        }
        assert_eq!(
            billing_error(500, Some(LOGIN_LOCATION)).to_string(),
            "Mistral API returned 500 Internal Server Error: boom"
        );
    }

    /// Runs the web source for `ctx` against `store`. Each tried Cookie header
    /// is logged; `respond` answers one header.
    fn fetch_web_with(
        ctx: &FetchContext,
        store: &FakeCookieStore,
        respond: impl Fn(&str) -> Result<ProviderFetchResult, ProviderError>,
    ) -> (Result<ProviderFetchResult, ProviderError>, Vec<String>) {
        let tried = RefCell::new(Vec::new());
        let result = futures::executor::block_on(MistralProvider::fetch_web(
            ctx,
            store,
            |header: String| {
                let response = respond(&header);
                tried.borrow_mut().push(header);
                std::future::ready(response)
            },
        ));
        (result, tried.into_inner())
    }

    fn fetch_sessions(
        store: &FakeCookieStore,
        respond: impl Fn(&str) -> Result<ProviderFetchResult, ProviderError>,
    ) -> (Result<ProviderFetchResult, ProviderError>, Vec<String>) {
        fetch_web_with(&FetchContext::default(), store, respond)
    }

    fn usage_unless_expired(header: &str) -> Result<ProviderFetchResult, ProviderError> {
        if header.contains("=valid") {
            Ok(ProviderFetchResult::new(
                UsageSnapshot::new(RateWindow::new(0.0)),
                "web",
            ))
        } else {
            Err(billing_error(302, Some(LOGIN_LOCATION)))
        }
    }

    #[test]
    fn tries_later_browser_sessions_after_a_login_redirect() {
        let store = FakeCookieStore::default()
            .cookies(
                BrowserType::Chrome,
                "admin.mistral.ai",
                &[("ory_session_cached", "expired")],
            )
            .cookies(
                BrowserType::Firefox,
                "admin.mistral.ai",
                &[("ory_session_firefox", "valid")],
            );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(result.is_ok());
        assert_eq!(
            tried,
            ["ory_session_cached=expired", "ory_session_firefox=valid"]
        );
    }

    #[test]
    fn every_session_redirecting_to_login_is_auth_required() {
        let store = FakeCookieStore::default()
            .cookies(
                BrowserType::Chrome,
                "admin.mistral.ai",
                &[("ory_session_a", "expired")],
            )
            .cookies(
                BrowserType::Firefox,
                "admin.mistral.ai",
                &[("ory_session_b", "expired")],
            );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(matches!(result, Err(ProviderError::AuthRequired)));
        assert_eq!(tried, ["ory_session_a=expired", "ory_session_b=expired"]);
    }

    #[test]
    fn other_session_errors_stop_before_later_browsers() {
        let store = FakeCookieStore::default()
            .cookies(
                BrowserType::Chrome,
                "admin.mistral.ai",
                &[("ory_session_a", "x")],
            )
            .cookies(
                BrowserType::Firefox,
                "admin.mistral.ai",
                &[("ory_session_b", "valid")],
            );

        let (result, tried) = fetch_sessions(&store, |_| Err(billing_error(500, None)));

        assert_eq!(
            result.err().map(|error| error.to_string()).as_deref(),
            Some("Mistral API returned 500 Internal Server Error: boom")
        );
        assert_eq!(tried, ["ory_session_a=x"]);
        assert!(
            store
                .reads()
                .iter()
                .all(|(browser, _)| *browser == BrowserType::Chrome)
        );
    }

    #[test]
    fn the_provider_reads_browser_sessions_itself() {
        assert!(MistralProvider::new().owns_browser_cookie_resolution());
    }

    #[test]
    fn browsers_without_an_ory_session_cookie_are_skipped() {
        let store = FakeCookieStore::default()
            .cookies(
                BrowserType::Chrome,
                "admin.mistral.ai",
                &[("csrftoken", "abc")],
            )
            .cookies(
                BrowserType::Firefox,
                "admin.mistral.ai",
                &[("ory_session_b", "valid")],
            );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(result.is_ok());
        assert_eq!(tried, ["ory_session_b=valid"]);

        let only_csrf = FakeCookieStore::default().cookies(
            BrowserType::Chrome,
            "admin.mistral.ai",
            &[("csrftoken", "abc")],
        );
        let (result, tried) = fetch_sessions(&only_csrf, usage_unless_expired);
        assert!(matches!(result, Err(ProviderError::NoCookies)));
        assert!(tried.is_empty());
    }

    /// One browser's cookie rows: `ory_session_main=<session>` on
    /// `session_host` plus cookies on admin.mistral.ai, .mistral.ai and
    /// auth.mistral.ai.
    fn one_browser_rows(
        session_host: &'static str,
        session: &'static str,
    ) -> [(&'static str, &'static str, &'static str); 4] {
        [
            ("admin.mistral.ai", "csrftoken", "c"),
            (session_host, "ory_session_main", session),
            (".mistral.ai", "_ga", "g"),
            ("auth.mistral.ai", "ory_kratos_continuity", "k"),
        ]
    }

    /// Adds `browser` to `store`, serving each domain read the rows a real
    /// cookie database returns for it: the domain itself and its subdomains,
    /// never a parent domain.
    fn with_browser(
        mut store: FakeCookieStore,
        browser: BrowserType,
        rows: &[(&'static str, &'static str, &'static str)],
    ) -> FakeCookieStore {
        for domain in COOKIE_DOMAINS {
            let read: Vec<_> = rows
                .iter()
                .copied()
                .filter(|(host, _, _)| {
                    let host = host.trim_start_matches('.');
                    host == domain || host.ends_with(&format!(".{domain}"))
                })
                .collect();
            store = store.host_cookies(browser, domain, &read);
        }
        store
    }

    fn browser_store(
        browser: BrowserType,
        rows: &[(&'static str, &'static str, &'static str)],
    ) -> FakeCookieStore {
        with_browser(FakeCookieStore::default(), browser, rows)
    }

    /// The header a shell-resolved fetch sends for Mistral: the first
    /// browser's cookies for the provider cookie domain.
    fn provider_cookie_domain_header(store: &FakeCookieStore) -> Option<String> {
        let domain =
            crate::providers::provider_cookie_domain(ProviderId::Mistral, &Settings::default())?;
        BrowserCookieScan::with_store(store, &[domain])
            .next()
            .map(|candidate| candidate.header())
    }

    fn shell_context(cookie_source: &str, pasted: Option<&str>) -> FetchContext {
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Mistral, cookie_source);
        let mut cookies = ManualCookies::default();
        if let Some(header) = pasted {
            cookies.set(ProviderId::Mistral.cli_name(), header);
        }
        build_fetch_context(
            ProviderId::Mistral,
            &settings,
            &cookies,
            &ApiKeys::default(),
            None,
        )
    }

    #[test]
    fn a_session_on_the_admin_host_sends_the_provider_cookie_domain_header() {
        let store = browser_store(
            BrowserType::Chrome,
            &one_browser_rows("admin.mistral.ai", "valid"),
        );
        let domain_header = provider_cookie_domain_header(&store);

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(result.is_ok());
        assert_eq!(
            domain_header.as_deref(),
            Some("csrftoken=c; ory_session_main=valid")
        );
        assert_eq!(tried, [domain_header.unwrap()]);
    }

    #[test]
    fn a_parent_domain_session_is_sent_from_the_mistral_ai_read() {
        let store = browser_store(
            BrowserType::Chrome,
            &one_browser_rows(".mistral.ai", "valid"),
        );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(result.is_ok());
        assert_eq!(
            provider_cookie_domain_header(&store).as_deref(),
            Some("csrftoken=c")
        );
        assert_eq!(
            tried,
            ["csrftoken=c; ory_session_main=valid; _ga=g; ory_kratos_continuity=k"]
        );
    }

    #[test]
    fn a_valid_first_browser_stops_before_later_browsers_are_read() {
        let store = with_browser(
            browser_store(
                BrowserType::Chrome,
                &one_browser_rows("admin.mistral.ai", "valid"),
            ),
            BrowserType::Edge,
            &[("admin.mistral.ai", "ory_session_edge", "valid")],
        );
        let domain_header = provider_cookie_domain_header(&store);

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(result.is_ok());
        assert_eq!(tried, [domain_header.unwrap()]);
        assert!(
            store
                .reads()
                .iter()
                .all(|(browser, _)| *browser == BrowserType::Chrome)
        );
    }

    #[test]
    fn an_expired_session_on_the_admin_host_costs_one_request() {
        let store = browser_store(
            BrowserType::Chrome,
            &one_browser_rows("admin.mistral.ai", "expired"),
        );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(matches!(result, Err(ProviderError::AuthRequired)));
        assert_eq!(tried, ["csrftoken=c; ory_session_main=expired"]);
    }

    #[test]
    fn an_expired_parent_domain_session_costs_one_request() {
        let store = browser_store(
            BrowserType::Chrome,
            &one_browser_rows(".mistral.ai", "expired"),
        );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(matches!(result, Err(ProviderError::AuthRequired)));
        assert_eq!(
            tried,
            ["csrftoken=c; ory_session_main=expired; _ga=g; ory_kratos_continuity=k"]
        );
    }

    #[test]
    fn two_expired_browsers_cost_one_request_each() {
        let store = with_browser(
            browser_store(
                BrowserType::Chrome,
                &one_browser_rows("admin.mistral.ai", "expired-chrome"),
            ),
            BrowserType::Edge,
            &one_browser_rows("admin.mistral.ai", "expired-edge"),
        );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(matches!(result, Err(ProviderError::AuthRequired)));
        assert_eq!(
            tried,
            [
                "csrftoken=c; ory_session_main=expired-chrome",
                "csrftoken=c; ory_session_main=expired-edge",
            ]
        );
    }

    #[test]
    fn a_rejected_session_is_not_resent_beside_a_new_one() {
        let store = browser_store(
            BrowserType::Chrome,
            &[
                ("admin.mistral.ai", "csrftoken", "c"),
                ("admin.mistral.ai", "ory_session_a", "expired"),
                (".mistral.ai", "ory_session_b", "valid"),
            ],
        );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(result.is_ok());
        assert_eq!(
            tried,
            [
                "csrftoken=c; ory_session_a=expired",
                "csrftoken=c; ory_session_b=valid",
            ]
        );
    }

    #[test]
    fn two_sessions_in_one_browser_are_each_sent_once() {
        let store = browser_store(
            BrowserType::Chrome,
            &[
                ("admin.mistral.ai", "csrftoken", "c"),
                ("admin.mistral.ai", "ory_session_a", "expired"),
                (".mistral.ai", "ory_session_b", "expired-too"),
            ],
        );

        let (result, tried) = fetch_sessions(&store, usage_unless_expired);

        assert!(matches!(result, Err(ProviderError::AuthRequired)));
        assert_eq!(
            tried,
            [
                "csrftoken=c; ory_session_a=expired",
                "csrftoken=c; ory_session_b=expired-too",
            ]
        );
    }

    #[test]
    fn a_pasted_cookie_is_the_only_session_tried() {
        let pasted = "ory_session_pasted=expired; csrftoken=p";
        let ctx = shell_context("manual", Some(pasted));
        let store = browser_store(
            BrowserType::Chrome,
            &one_browser_rows("admin.mistral.ai", "valid"),
        );

        let (result, tried) = fetch_web_with(&ctx, &store, usage_unless_expired);

        assert!(matches!(result, Err(ProviderError::AuthRequired)));
        assert_eq!(tried, [pasted]);
        assert!(store.reads().is_empty());
    }

    #[test]
    fn the_shell_passes_a_saved_cookie_through_and_off_keeps_only_the_key() {
        let pasted = "ory_session_pasted=valid; csrftoken=p";
        for cookie_source in ["manual", "auto"] {
            let ctx = shell_context(cookie_source, Some(pasted));
            assert_eq!(ctx.source_mode, SourceMode::Auto, "{cookie_source}");
            assert_eq!(ctx.manual_cookie_header.as_deref(), Some(pasted));
            assert!(!ctx.manual_cookie_missing);
        }

        let off = shell_context("off", None);
        assert_eq!(off.source_mode, SourceMode::Auto);
        assert!(off.manual_cookie_header.is_none());
        assert!(off.manual_cookie_missing);
    }

    #[test]
    fn manual_without_a_pasted_cookie_reads_browsers_in_the_provider() {
        let ctx = shell_context("manual", None);
        assert_eq!(ctx.source_mode, SourceMode::Auto);
        assert!(ctx.manual_cookie_header.is_none());
        assert!(!ctx.manual_cookie_missing);
        let store = browser_store(
            BrowserType::Chrome,
            &one_browser_rows("admin.mistral.ai", "valid"),
        );

        let (result, tried) = fetch_web_with(&ctx, &store, usage_unless_expired);

        assert!(result.is_ok());
        assert_eq!(tried, ["csrftoken=c; ory_session_main=valid"]);
    }

    #[test]
    fn extracts_csrf_token_from_cookie_header() {
        assert_eq!(
            MistralProvider::csrf_from_cookie_header("foo=bar; csrftoken=abc123; ory_session=x"),
            Some("abc123")
        );
    }

    #[test]
    fn ignores_non_finite_prices() {
        let billing: BillingResponse = serde_json::from_value(serde_json::json!({
            "prices": [
                { "billing_metric": "mistral-large", "billing_group": "input", "price": "1e309" }
            ],
            "completion": {
                "models": {
                    "mistral-large": {
                        "input": [
                            { "billing_metric": "mistral-large", "billing_group": "input", "value": 1000 }
                        ]
                    }
                }
            }
        }))
        .unwrap();

        let summary = MistralProvider::summarize_billing(billing).unwrap();

        assert_eq!(summary.total_cost, 0.0);
    }

    #[test]
    fn preserves_signed_lanes_when_the_checked_total_cancels() {
        let billing: BillingResponse = serde_json::from_value(serde_json::json!({
            "completion": {
                "models": {
                    "fixture": {
                        "input": [{"value": i64::MAX}],
                        "cached": [{"value": -1}],
                        "output": [{"value": 1}]
                    }
                }
            }
        }))
        .unwrap();

        let summary = MistralProvider::summarize_billing(billing).unwrap();
        assert_eq!(summary.total_input_tokens, i64::MAX);
        assert_eq!(summary.total_cached_tokens, -1);
        assert_eq!(summary.total_output_tokens, 1);
    }

    #[test]
    fn rejects_same_lane_token_overflow_during_aggregation() {
        let billing: BillingResponse = serde_json::from_value(serde_json::json!({
            "completion": {
                "models": {
                    "fixture": {
                        "input": [{"value": i64::MAX}, {"value": 1}]
                    }
                }
            }
        }))
        .unwrap();

        assert!(matches!(
            MistralProvider::summarize_billing(billing),
            Err(ProviderError::Parse(message)) if message.contains("token count")
        ));
    }

    /// Model `fixture` priced at 0.25 per billed unit, wrapped for one category.
    fn fixture_billing(category: &str, model: serde_json::Value) -> BillingResponse {
        let models = serde_json::json!({ "models": { "fixture": model } });
        let mut payload = serde_json::json!({
            "prices": [{ "billing_metric": "fixture", "billing_group": "unit", "price": "0.25" }],
        });
        payload[category] = if category == "vibe_code" {
            serde_json::json!({ "completion": models })
        } else {
            models
        };
        serde_json::from_value(payload).unwrap()
    }

    fn fixture_entry(value: Option<i64>, paid: Option<i64>) -> serde_json::Value {
        let mut entry = serde_json::json!({ "billing_metric": "fixture", "billing_group": "unit" });
        if let Some(value) = value {
            entry["value"] = value.into();
        }
        if let Some(paid) = paid {
            entry["value_paid"] = paid.into();
        }
        entry
    }

    #[test]
    fn plan_covered_consumption_counts_tokens_separately_from_billed_spend() {
        for category in ["completion", "chat", "vibe_code"] {
            let billing = fixture_billing(
                category,
                serde_json::json!({
                    "input": [fixture_entry(Some(1000), Some(0))],
                    "output": [fixture_entry(Some(500), Some(200))],
                    "cached": [fixture_entry(Some(300), Some(0))],
                }),
            );
            let summary = MistralProvider::summarize_billing(billing).unwrap();
            assert_eq!(summary.total_input_tokens, 1000, "{category}");
            assert_eq!(summary.total_output_tokens, 500, "{category}");
            assert_eq!(summary.total_cached_tokens, 300, "{category}");
            assert_eq!(summary.model_count, 1, "{category}");
            assert_eq!(summary.total_cost, 50.0, "{category}");
        }
    }

    #[test]
    fn missing_consumed_or_billed_units_use_the_available_count() {
        for entry in [fixture_entry(Some(20), None), fixture_entry(None, Some(20))] {
            let billing = fixture_billing("completion", serde_json::json!({ "input": [entry] }));
            let summary = MistralProvider::summarize_billing(billing).unwrap();
            assert_eq!(summary.total_input_tokens, 20);
            assert_eq!(summary.total_cost, 5.0);
        }
    }

    #[test]
    fn categories_aggregate_together_and_count_each_model_entry_once() {
        let billing: BillingResponse = serde_json::from_value(serde_json::json!({
            "prices": [{ "billing_metric": "fixture", "billing_group": "unit", "price": "0.25" }],
            "completion": { "models": { "a": { "input": [fixture_entry(Some(10), Some(10))] } } },
            "chat": { "models": { "b": { "input": [fixture_entry(Some(20), Some(0))] } } },
            "vibe_code": { "completion": { "models": {
                "c": { "output": [fixture_entry(Some(30), Some(4))] }
            } } },
        }))
        .unwrap();
        let summary = MistralProvider::summarize_billing(billing).unwrap();
        assert_eq!(summary.total_input_tokens, 30);
        assert_eq!(summary.total_output_tokens, 30);
        assert_eq!(summary.model_count, 3);
        assert_eq!(summary.total_cost, 3.5);
    }

    #[test]
    fn cost_only_categories_do_not_sum_token_lanes() {
        let entries = serde_json::json!({
            "input": [fixture_entry(Some(i64::MAX), None), fixture_entry(Some(1), None)]
        });
        let billing: BillingResponse = serde_json::from_value(serde_json::json!({
            "prices": [{ "billing_metric": "fixture", "billing_group": "unit", "price": "0.25" }],
            "ocr": { "models": { "fixture": entries } },
        }))
        .unwrap();
        let summary = MistralProvider::summarize_billing(billing).unwrap();
        assert_eq!(summary.total_input_tokens, 0);
        assert_eq!(summary.model_count, 0);
        assert!(summary.total_cost > 0.0);
    }

    #[test]
    fn paid_zero_does_not_hide_an_unrepresentable_consumed_value() {
        let entry = fixture_entry(Some(i64::MAX), Some(0));
        let billing = fixture_billing(
            "completion",
            serde_json::json!({ "input": [entry.clone(), entry] }),
        );
        assert!(matches!(
            MistralProvider::summarize_billing(billing),
            Err(ProviderError::Parse(message)) if message.contains("token count")
        ));
    }

    #[test]
    fn consumed_totals_stay_checked_across_api_chat_and_vibe_categories() {
        let big = serde_json::json!({ "input": [fixture_entry(Some(i64::MAX), None)] });
        let one = serde_json::json!({ "input": [fixture_entry(Some(1), None)] });
        for mut payload in [
            serde_json::json!({ "chat": { "models": { "fixture": one } } }),
            serde_json::json!({ "vibe_code": { "completion": { "models": { "fixture": one } } } }),
        ] {
            payload["completion"] = serde_json::json!({ "models": { "fixture": big } });
            let billing: BillingResponse = serde_json::from_value(payload).unwrap();
            assert!(matches!(
                MistralProvider::summarize_billing(billing),
                Err(ProviderError::Parse(message)) if message.contains("token count")
            ));
        }
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use crate::browser::cookies::{Cookie, CookieError};
    use crate::browser::detection::{BrowserProfile, BrowserType, DetectedBrowser};
    use crate::browser::session_scan::BrowserCookieStore;
    use proptest::prelude::*;
    use std::cell::RefCell;
    use std::path::PathBuf;

    /// Session cookies draw from a tiny name/value pool so the exact same
    /// `name=value` string recurs across browsers and domains, the way one
    /// Mistral session shows up under several cookie domains.
    const SESSION_NAMES: [&str; 3] = ["ory_session_a", "ory_session_b", "ory_session_c"];
    const SESSION_VALUES: [&str; 2] = ["s1", "s2"];
    const OTHER_NAMES: [&str; 4] = ["csrftoken", "_ga", "ory_kratos_continuity", "theme"];
    const OTHER_VALUES: [&str; 2] = ["n1", "n2"];
    /// Every generated read carries this marker; its value steers the fake
    /// fetch to `AuthRequired` (`r`) or success (`a`).
    const PROBE_COOKIE: &str = "zz_probe";

    #[derive(Debug, Clone, Copy)]
    enum CookieSpec {
        Session(usize, usize),
        Other(usize, usize),
    }

    /// One (browser, domain) read: the cookies it returns and whether the
    /// fetch outcome is a rejection. `None` reads as an empty cookie set.
    type CellSpec = Option<(Vec<CookieSpec>, bool)>;
    /// One cell per entry of `COOKIE_DOMAINS`.
    type BrowserSpec = Vec<CellSpec>;
    type SessionsSpec = Vec<BrowserSpec>;

    fn cookie_spec() -> impl Strategy<Value = CookieSpec> {
        prop_oneof![
            3 => (0usize..SESSION_NAMES.len(), 0usize..SESSION_VALUES.len())
                .prop_map(|(name, value)| CookieSpec::Session(name, value)),
            1 => (0usize..OTHER_NAMES.len(), 0usize..OTHER_VALUES.len())
                .prop_map(|(name, value)| CookieSpec::Other(name, value)),
        ]
    }

    fn cell_spec() -> impl Strategy<Value = CellSpec> {
        prop::option::of((prop::collection::vec(cookie_spec(), 0..=3), any::<bool>()))
    }

    fn browser_spec() -> impl Strategy<Value = BrowserSpec> {
        prop::collection::vec(cell_spec(), COOKIE_DOMAINS.len()..=COOKIE_DOMAINS.len())
    }

    fn sessions_spec() -> impl Strategy<Value = SessionsSpec> {
        prop::collection::vec(browser_spec(), 1..=5)
    }

    /// In-memory browsers serving the generated per-domain cookie lists.
    struct PropCookieStore {
        browsers: Vec<BrowserType>,
        /// cells[browser][domain] -> resolved cookies for that read.
        cells: Vec<Vec<Vec<Cookie>>>,
    }

    impl PropCookieStore {
        fn cookie(name: &str, value: &str, domain: &str) -> Cookie {
            Cookie {
                name: name.to_string(),
                value: value.to_string(),
                domain: domain.to_string(),
                path: "/".to_string(),
                expires: None,
                is_secure: true,
                is_http_only: true,
            }
        }

        fn build(spec: &SessionsSpec) -> Self {
            let mut browsers = Vec::new();
            let mut cells = Vec::new();
            for (bi, browser) in spec.iter().enumerate() {
                browsers.push(BrowserType::all()[bi % BrowserType::all().len()]);
                let mut domain_cells = Vec::with_capacity(browser.len());
                for (di, cell) in browser.iter().enumerate() {
                    let mut cookies = Vec::new();
                    if let Some((specs, reject)) = cell {
                        for spec in specs {
                            let (name, value) = match *spec {
                                CookieSpec::Session(name, value) => {
                                    (SESSION_NAMES[name], SESSION_VALUES[value])
                                }
                                CookieSpec::Other(name, value) => {
                                    (OTHER_NAMES[name], OTHER_VALUES[value])
                                }
                            };
                            cookies.push(Self::cookie(name, value, COOKIE_DOMAINS[di]));
                        }
                        cookies.push(Self::cookie(
                            PROBE_COOKIE,
                            if *reject { "r" } else { "a" },
                            COOKIE_DOMAINS[di],
                        ));
                    }
                    domain_cells.push(cookies);
                }
                cells.push(domain_cells);
            }
            Self { browsers, cells }
        }
    }

    impl BrowserCookieStore for PropCookieStore {
        fn detect_browsers(&self) -> Vec<DetectedBrowser> {
            self.browsers
                .iter()
                .map(|browser_type| DetectedBrowser {
                    browser_type: *browser_type,
                    user_data_dir: PathBuf::from("prop"),
                    profiles: vec![BrowserProfile {
                        name: "Default".to_string(),
                        path: PathBuf::from("prop/Default"),
                        is_default: true,
                    }],
                })
                .collect()
        }

        fn read_cookies(
            &self,
            browser: &DetectedBrowser,
            domain: &str,
        ) -> Result<Vec<Cookie>, CookieError> {
            let bi = self
                .browsers
                .iter()
                .position(|ty| *ty == browser.browser_type)
                .unwrap_or(usize::MAX);
            let di = COOKIE_DOMAINS
                .iter()
                .position(|candidate| *candidate == domain)
                .unwrap_or(usize::MAX);
            Ok(self
                .cells
                .get(bi)
                .and_then(|cells| cells.get(di))
                .cloned()
                .unwrap_or_default())
        }
    }

    proptest! {
        /// B060 (0.85.0, fix commit b55bfee74 "Port upstream 0.85.0: drop
        /// rejected Mistral sessions from later headers"): within one refresh
        /// a cookie already rejected with `AuthRequired` must never be sent
        /// again in a later header, and a header left with no new
        /// `ory_session_*` cookie must never be fetched.
        #[test]
        fn rejected_sessions_are_dropped_from_later_headers(spec in sessions_spec()) {
            let store = PropCookieStore::build(&spec);
            let sessions = crate::providers::browser_cookie_sessions_from(
                store,
                &FetchContext::default(),
                &COOKIE_DOMAINS,
            );
            let tried = RefCell::new(Vec::new());
            let result = futures::executor::block_on(MistralProvider::fetch_browser_sessions(
                sessions,
                |header: String| {
                    let reject = header.contains("zz_probe=r");
                    tried.borrow_mut().push((header, reject));
                    std::future::ready(if reject {
                        Err(ProviderError::AuthRequired)
                    } else {
                        Ok(ProviderFetchResult::new(
                            UsageSnapshot::new(RateWindow::new(0.0)),
                            "web",
                        ))
                    })
                },
            ));

            let mut rejected: Vec<String> = Vec::new();
            let mut fetched = 0usize;
            let mut accepted = false;
            for (header, reject) in tried.into_inner() {
                fetched += 1;
                let cookies: Vec<&str> = header
                    .split(';')
                    .map(str::trim)
                    .filter(|cookie| !cookie.is_empty())
                    .collect();
                for cookie in &cookies {
                    prop_assert!(
                        !rejected.iter().any(|seen| seen == cookie),
                        "rejected cookie {cookie:?} was sent again in {header:?}"
                    );
                }
                prop_assert!(
                    cookies.iter().any(|cookie| cookie.starts_with("ory_session_")),
                    "fetched a header with no ory_session cookie: {header:?}"
                );
                if reject {
                    rejected.extend(
                        cookies
                            .iter()
                            .filter(|cookie| cookie.starts_with("ory_session_"))
                            .map(|cookie| (*cookie).to_owned()),
                    );
                } else {
                    accepted = true;
                }
            }
            prop_assert_eq!(result.is_ok(), accepted);
            if !accepted && fetched > 0 {
                prop_assert!(
                    matches!(&result, Err(ProviderError::AuthRequired)),
                    "every fetched session was rejected but the result was not AuthRequired"
                );
            }
        }
    }

    fn plant_vibe(dir: &Path) -> PathBuf {
        let name = if cfg!(windows) { "vibe.exe" } else { "vibe" };
        let file = dir.join(name);
        std::fs::write(&file, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        file
    }

    #[test]
    fn vibe_version_parser_accepts_only_vibe_semver() {
        assert_eq!(
            parse_vibe_version("vibe 3.2.7\n"),
            Some("vibe 3.2.7".to_string())
        );
        assert_eq!(
            parse_vibe_version("  vibe 3.2.7  "),
            Some("vibe 3.2.7".to_string())
        );
        assert_eq!(parse_vibe_version("other tool 3.2.7"), None);
        assert_eq!(parse_vibe_version("vibe 3.2"), None);
        assert_eq!(parse_vibe_version("vibe 3.2.7.1"), None);
        assert_eq!(parse_vibe_version("vibe 3.2.x"), None);
        assert_eq!(parse_vibe_version(""), None);
    }

    #[test]
    fn vibe_search_dirs_put_path_before_local_bin() {
        let path_dir = tempfile::tempdir().unwrap();
        let home_dir = tempfile::tempdir().unwrap();
        let local_bin = home_dir.path().join(".local").join("bin");
        std::fs::create_dir_all(&local_bin).unwrap();
        let path_vibe = plant_vibe(path_dir.path());
        let local_vibe = plant_vibe(&local_bin);
        let path_var = std::env::join_paths([path_dir.path()]).unwrap();
        let dirs = vibe_search_dirs(Some(&path_var), Some(home_dir.path()));
        assert_eq!(dirs, vec![path_dir.path().to_path_buf(), local_bin.clone()]);
        assert_eq!(find_vibe_in_dirs(&dirs), Some(path_vibe.clone()));
        std::fs::remove_file(&path_vibe).unwrap();
        assert_eq!(find_vibe_in_dirs(&dirs), Some(local_vibe));
    }

    #[test]
    fn vibe_search_dirs_drop_relative_path_entries() {
        let absolute = std::env::temp_dir();
        let joined = std::env::join_paths([absolute.clone()]).unwrap();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let raw = format!("{}{sep}relative-bin{sep}{sep}.", joined.to_string_lossy());
        let dirs = vibe_search_dirs(Some(OsStr::new(&raw)), None);
        assert_eq!(dirs, vec![absolute]);
    }
}
