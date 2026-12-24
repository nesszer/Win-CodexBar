//! StepFun provider implementation.
//!
//! Supports an existing Oasis-Token via Preferences/environment. The upstream
//! username/password login flow is intentionally not automated in the Windows
//! shell yet; storing the resulting token keeps the provider usable without
//! retaining a password.

use async_trait::async_trait;
use base64::Engine as _;
use chrono::{DateTime, TimeZone, Utc};
use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;

use crate::core::{
    ApiRegionOption, EnvAuthConfig, FetchContext, Provider, ProviderError, ProviderFetchResult,
    ProviderId, RateWindow, SourceMode, UsageSnapshot,
};
use crate::locale::LocaleKey;

const STEPFUN_RATE_LIMIT_PATH: &str =
    "/api/step.openapi.devcenter.Dashboard/QueryStepPlanRateLimit";
const STEPFUN_PLAN_STATUS_PATH: &str = "/api/step.openapi.devcenter.Dashboard/GetStepPlanStatus";
const STEPFUN_REFRESH_TOKEN_PATH: &str =
    "/passport/proto.api.passport.v1.PassportService/RefreshToken";
const STEPFUN_WEB_ID: &str = "c8a1002d2c457e758785a9979832217c7c0b884c";
const REGION_MISMATCH: &str = "The Oasis-Token does not match the selected StepFun region.";
const CREDIT_LABEL: &str = "Credit";
const NO_CREDIT_BALANCE: &str = "No credit balance reported";
const STEPFUN_TOKEN_ENVS: [&str; 2] = ["STEPFUN_OASIS_TOKEN", "STEPFUN_TOKEN"];

/// StepFun's two console gateways. Login, refresh and quota requests never
/// cross between them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    China,
    International,
}

impl Region {
    /// Stored region setting. Only `intl` (case-insensitive) selects the
    /// international gateway; anything else or unset uses China mainland.
    fn from_setting(raw: Option<&str>) -> Self {
        match raw
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("intl") => Self::International,
            _ => Self::China,
        }
    }

    fn setting_value(self) -> &'static str {
        match self {
            Self::China => "cn",
            Self::International => "intl",
        }
    }

    fn host(self) -> &'static str {
        match self {
            Self::China => "platform.stepfun.com",
            Self::International => "platform.stepfun.ai",
        }
    }

    fn app_id(self) -> &'static str {
        match self {
            Self::China => "10300",
            Self::International => "20700",
        }
    }

    fn credential_target(self) -> &'static str {
        match self {
            Self::China => "codexbar-stepfun",
            Self::International => "codexbar-stepfun-intl",
        }
    }

    fn dashboard_url(self) -> &'static str {
        match self {
            Self::China => "https://platform.stepfun.com/plan-usage",
            Self::International => "https://platform.stepfun.ai/plan-usage",
        }
    }
}

/// Settings region picker: China mainland first, the default.
const REGIONS: &[ApiRegionOption] = &[
    ApiRegionOption {
        value: "cn",
        label_key: LocaleKey::RegionStepFunChina,
        literal_label: None,
    },
    ApiRegionOption {
        value: "intl",
        label_key: LocaleKey::RegionStepFunInternational,
        literal_label: None,
    },
];

/// Console link for the stored region; unset or unknown values use China mainland.
pub fn dashboard_url_for_region(value: Option<&str>) -> &'static str {
    Region::from_setting(value).dashboard_url()
}

#[derive(Debug, Default, Deserialize)]
struct StepFunRateLimitResponse {
    status: Option<i64>,
    code: Option<i64>,
    message: Option<String>,
    desc: Option<String>,
    five_hour_usage_left_rate: Option<FlexibleNumber>,
    weekly_usage_left_rate: Option<FlexibleNumber>,
    five_hour_usage_reset_time: Option<FlexibleTimestamp>,
    weekly_usage_reset_time: Option<FlexibleTimestamp>,
    plan_family: Option<FlexibleNumber>,
    plan_credit_rate_limit: Option<StepFunPlanCreditRateLimit>,
    // International credit plans can report the subscription balance directly.
    subscription_credit_left_rate: Option<FlexibleNumber>,
    subscription_credit_reset_time: Option<FlexibleTimestamp>,
}

impl StepFunRateLimitResponse {
    /// StepFun serves two Step Plan billing models. The Coding Plan meters
    /// rolling 5-hour / weekly windows; the Token Plan meters a monthly Credit
    /// pool through `plan_credit_rate_limit` and reports its rolling windows as
    /// 0 with a `"0"` reset time ("no window configured", not "used up").
    ///
    /// Classify by the payload shape: a live rolling window means Coding Plan,
    /// no window plus a credit pool means Token Plan. `plan_family == 2` only
    /// breaks the tie for an ambiguous payload, so a future family-id change
    /// cannot flip a windowed plan onto the credit renderer or vice versa.
    fn is_credit_plan(&self) -> bool {
        let has_live_window = [
            &self.five_hour_usage_reset_time,
            &self.weekly_usage_reset_time,
        ]
        .into_iter()
        .any(|reset| reset.as_ref().is_some_and(|ts| ts.0 > 0));
        if has_live_window {
            return false;
        }
        if self.subscription_credit_left_rate.is_some() {
            return true;
        }
        if self
            .plan_credit_rate_limit
            .as_ref()
            .is_some_and(StepFunPlanCreditRateLimit::has_credit_pool)
        {
            return true;
        }
        self.plan_family
            .as_ref()
            .is_some_and(|family| family.0 == 2.0)
    }
}

/// The `plan_credit_rate_limit` object returned for credit-based plans.
#[derive(Debug, Default, Deserialize)]
struct StepFunPlanCreditRateLimit {
    subscription_credit_left_rate: Option<FlexibleNumber>,
    subscription_credit_reset_time: Option<FlexibleTimestamp>,
    topup_credit_left_rate: Option<FlexibleNumber>,
    credit_buckets: Option<Vec<StepFunCreditBucket>>,
}

#[derive(Debug, Default, Deserialize)]
struct StepFunCreditBucket {
    credit_total: Option<FlexibleNumber>,
    credit_residual: Option<FlexibleNumber>,
}

impl StepFunPlanCreditRateLimit {
    fn has_credit_pool(&self) -> bool {
        self.subscription_credit_left_rate.is_some()
            || self.topup_credit_left_rate.is_some()
            || self
                .credit_buckets
                .as_ref()
                .is_some_and(|buckets| !buckets.is_empty())
    }

    /// Remaining fraction of the credit pool, or `None` when no balance is reported.
    ///
    /// Subscription and top-up rates are independent fractions, so adding them
    /// does not give a combined rate; absolute bucket balances are preferred.
    /// Without usable bucket sizes the subscription rate is the plan allowance
    /// and the top-up rate is used only when no subscription rate is present.
    fn left_rate(&self) -> Option<f64> {
        let buckets = self.credit_buckets.as_deref().unwrap_or_default();
        let balances: Vec<(f64, f64)> = buckets
            .iter()
            .filter_map(StepFunCreditBucket::balance)
            .collect();
        if !buckets.is_empty() && balances.len() == buckets.len() {
            let total: f64 = balances.iter().map(|(total, _)| total).sum();
            let residual: f64 = balances.iter().map(|(_, residual)| residual).sum();
            return Some(residual / total);
        }
        self.subscription_credit_left_rate
            .as_ref()
            .or(self.topup_credit_left_rate.as_ref())
            .map(|rate| rate.0)
    }
}

impl StepFunCreditBucket {
    /// `(total, residual)` when the bucket carries a sound balance.
    fn balance(&self) -> Option<(f64, f64)> {
        let total = self.credit_total.as_ref()?.0;
        let residual = self.credit_residual.as_ref()?.0;
        (total.is_finite()
            && residual.is_finite()
            && total > 0.0
            && (0.0..=total).contains(&residual))
        .then_some((total, residual))
    }
}

#[derive(Debug, Deserialize)]
struct FlexibleNumber(#[serde(deserialize_with = "deserialize_f64")] f64);

#[derive(Debug, Deserialize)]
struct FlexibleTimestamp(#[serde(deserialize_with = "deserialize_i64")] i64);

#[derive(Debug, Deserialize)]
struct StepFunPlanStatusResponse {
    status: Option<i64>,
    subscription: Option<StepFunSubscription>,
}

#[derive(Debug, Deserialize)]
struct StepFunSubscription {
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StepFunRefreshTokenResponse {
    access_token: Option<StepFunTokenPair>,
    refresh_token: Option<StepFunTokenPair>,
}

#[derive(Debug, Deserialize)]
struct StepFunTokenPair {
    raw: String,
}

pub struct StepFunProvider {
    client: Client,
    /// Test-only override of the gateway origin. Production leaves it unset.
    base_url: Option<String>,
}

impl StepFunProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| Client::new()),
            base_url: None,
        }
    }

    #[cfg(test)]
    fn with_base_url(base_url: &str) -> Self {
        Self {
            base_url: Some(base_url.trim_end_matches('/').to_owned()),
            ..Self::new()
        }
    }

    fn platform_url(&self, region: Region) -> String {
        self.base_url
            .clone()
            .unwrap_or_else(|| format!("https://{}", region.host()))
    }

    fn url(&self, region: Region, path: &str) -> String {
        format!("{}{path}", self.platform_url(region))
    }

    fn token(api_key: Option<&str>, region: Region) -> Result<String, ProviderError> {
        resolve_token(api_key, region.credential_target(), &STEPFUN_TOKEN_ENVS)
    }

    async fn fetch_token(
        &self,
        token: &str,
        region: Region,
    ) -> Result<UsageSnapshot, ProviderError> {
        match self.fetch_token_once(token, region).await {
            Ok(snapshot) => Ok(snapshot),
            Err(error)
                if is_authentication_failure(&error)
                    && token_parts(token).refresh_token.is_some() =>
            {
                let refreshed = self.refresh_token(token, region).await?;
                self.persist_refreshed_token(&refreshed, region);
                self.fetch_token_once(&refreshed, region)
                    .await
                    .map_err(|retry_error| {
                        if is_authentication_failure(&retry_error) {
                            ProviderError::AuthRequired
                        } else {
                            retry_error
                        }
                    })
            }
            Err(error) => Err(error),
        }
    }

    async fn fetch_token_once(
        &self,
        token: &str,
        region: Region,
    ) -> Result<UsageSnapshot, ProviderError> {
        let normalized = normalize_token(token);
        let rate_limit_url = self.url(region, STEPFUN_RATE_LIMIT_PATH);
        let rate_limit = self
            .post_json::<StepFunRateLimitResponse>(&rate_limit_url, &normalized, region)
            .await?;
        let plan_status_url = self.url(region, STEPFUN_PLAN_STATUS_PATH);
        let plan_name = self
            .post_json::<StepFunPlanStatusResponse>(&plan_status_url, &normalized, region)
            .await
            .ok()
            .and_then(|response| {
                (response.status == Some(1))
                    .then_some(response.subscription)
                    .flatten()
                    .and_then(|subscription| subscription.name)
            });
        snapshot_from_response(&rate_limit, plan_name)
    }

    async fn refresh_token(&self, token: &str, region: Region) -> Result<String, ProviderError> {
        let normalized = normalize_token(token);
        let refresh_url = self.url(region, STEPFUN_REFRESH_TOKEN_PATH);
        let response = self
            .post_json::<StepFunRefreshTokenResponse>(&refresh_url, &normalized, region)
            .await?;
        let access = response
            .access_token
            .map(|token| token.raw)
            .filter(|token| !token.trim().is_empty())
            .ok_or_else(|| ProviderError::AuthRequired)?;
        let combined = combined_token(
            &access,
            response
                .refresh_token
                .as_ref()
                .map(|token| token.raw.as_str()),
        );
        web_id_for_token(&combined, region)?;
        Ok(combined)
    }

    fn persist_refreshed_token(&self, token: &str, region: Region) {
        if self.base_url.is_some() {
            return;
        }
        if let Ok(entry) = keyring::Entry::new(region.credential_target(), "api_key")
            && let Err(error) = entry.set_password(token)
        {
            tracing::debug!("Could not persist refreshed StepFun token: {error}");
        }
    }

    async fn post_json<T: for<'de> Deserialize<'de>>(
        &self,
        url: &str,
        token: &str,
        region: Region,
    ) -> Result<T, ProviderError> {
        let web_id = web_id_for_token(token, region)?;
        let response = self
            .client
            .post(url)
            .header("content-type", "application/json")
            .header("oasis-appid", region.app_id())
            .header("oasis-platform", "web")
            .header("oasis-webid", web_id.as_str())
            .header(
                "Cookie",
                format!("Oasis-Token={token}; Oasis-Webid={web_id}"),
            )
            .body("{}")
            .send()
            .await?;

        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            return Err(ProviderError::AuthRequired);
        }
        if !response.status().is_success() {
            return Err(ProviderError::Other(format!(
                "StepFun API returned status {}",
                response.status()
            )));
        }
        response
            .json::<T>()
            .await
            .map_err(|e| ProviderError::Parse(format!("Failed to parse StepFun response: {e}")))
    }
}

/// Validate the token against the selected region and pick the Oasis-Webid.
///
/// The refresh half of an `access...refresh` pair carries the `device_id`
/// claim, so it is checked first. A mismatched `app_id` rejects the token
/// before any request leaves the device; claims never select a host.
fn web_id_for_token(token: &str, region: Region) -> Result<String, ProviderError> {
    let mut device_id: Option<String> = None;
    for half in token.rsplit("...") {
        let Some(claims) = jwt_claims(half) else {
            continue;
        };
        if let Some(app_id) = claims.get("app_id")
            && !claim_matches_app_id(app_id, region.app_id())
        {
            return Err(ProviderError::Other(REGION_MISMATCH.into()));
        }
        if device_id.is_none() {
            device_id = claims
                .get("device_id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
        }
    }
    Ok(device_id.unwrap_or_else(|| STEPFUN_WEB_ID.to_owned()))
}

fn claim_matches_app_id(value: &Value, app_id: &str) -> bool {
    match value {
        Value::Number(number) => {
            number
                .as_i64()
                .is_some_and(|value| value.to_string() == app_id)
                || number.as_f64().is_some_and(|value| {
                    app_id
                        .parse::<f64>()
                        .is_ok_and(|expected| value == expected)
                })
        }
        Value::String(text) => text == app_id,
        _ => false,
    }
}

fn jwt_claims(jwt: &str) -> Option<serde_json::Map<String, Value>> {
    let payload = jwt.split('.').nth(1)?;
    let data = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice::<Value>(&data)
        .ok()?
        .as_object()
        .cloned()
}

fn snapshot_from_response(
    response: &StepFunRateLimitResponse,
    plan_name: Option<String>,
) -> Result<UsageSnapshot, ProviderError> {
    if response.status != Some(1) {
        let msg = response
            .message
            .clone()
            .or_else(|| response.desc.clone())
            .or_else(|| response.code.map(|code| code.to_string()))
            .unwrap_or_else(|| "unknown".into());
        if is_authentication_message(&msg) {
            return Err(ProviderError::AuthRequired);
        }
        return Err(ProviderError::Other(format!("StepFun API error: {msg}")));
    }

    let login_method = plan_name
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Oasis-Token".into());

    if response.is_credit_plan() {
        return Ok(credit_snapshot(response).with_login_method(login_method));
    }

    let five_left = response
        .five_hour_usage_left_rate
        .as_ref()
        .ok_or_else(|| ProviderError::Parse("Missing StepFun five-hour usage".into()))?
        .0;
    let weekly_left = response
        .weekly_usage_left_rate
        .as_ref()
        .ok_or_else(|| ProviderError::Parse("Missing StepFun weekly usage".into()))?
        .0;
    let five_reset = response
        .five_hour_usage_reset_time
        .as_ref()
        .and_then(|ts| Utc.timestamp_opt(ts.0, 0).single());
    let weekly_reset = response
        .weekly_usage_reset_time
        .as_ref()
        .and_then(|ts| Utc.timestamp_opt(ts.0, 0).single());

    let primary = RateWindow::with_details(
        (1.0 - five_left).clamp(0.0, 1.0) * 100.0,
        Some(300),
        five_reset,
        five_reset.map(reset_description),
    );
    let secondary = RateWindow::with_details(
        (1.0 - weekly_left).clamp(0.0, 1.0) * 100.0,
        Some(10080),
        weekly_reset,
        weekly_reset.map(reset_description),
    );

    Ok(UsageSnapshot::new(primary)
        .with_secondary(secondary)
        .with_login_method(login_method))
}

/// Credit plans populate only the primary lane, including balances without a
/// reset timestamp, and never invent a reset date.
fn credit_snapshot(response: &StepFunRateLimitResponse) -> UsageSnapshot {
    let credit = response.plan_credit_rate_limit.as_ref();
    let left_rate = credit
        .and_then(StepFunPlanCreditRateLimit::left_rate)
        .or_else(|| {
            response
                .subscription_credit_left_rate
                .as_ref()
                .map(|rate| rate.0)
        });
    let primary = match left_rate {
        Some(left_rate) => {
            let reset = credit
                .and_then(|credit| credit.subscription_credit_reset_time.as_ref())
                .or(response.subscription_credit_reset_time.as_ref())
                .filter(|ts| ts.0 > 0)
                .and_then(|ts| Utc.timestamp_opt(ts.0, 0).single());
            RateWindow::with_details(
                (1.0 - left_rate).clamp(0.0, 1.0) * 100.0,
                RateWindow::monthly_window_minutes(reset),
                reset,
                reset.map(reset_description),
            )
        }
        None => RateWindow::informational(NO_CREDIT_BALANCE),
    };
    UsageSnapshot::new(primary).with_primary_label(CREDIT_LABEL)
}

struct StepFunTokenParts {
    access_token: String,
    refresh_token: Option<String>,
}

fn token_parts(token: &str) -> StepFunTokenParts {
    let normalized = normalize_token(token);
    let (access_token, refresh_token) = normalized
        .split_once("...")
        .map(|(access, refresh)| {
            (
                access.trim().to_string(),
                Some(refresh.trim().to_string()).filter(|value| !value.is_empty()),
            )
        })
        .unwrap_or_else(|| (normalized.trim().to_string(), None));
    StepFunTokenParts {
        access_token,
        refresh_token,
    }
}

fn normalize_token(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((_, tail)) = trimmed.split_once("Oasis-Token=") {
        return tail.split(';').next().unwrap_or(tail).trim().to_string();
    }
    trimmed.to_string()
}

fn combined_token(access_token: &str, refresh_token: Option<&str>) -> String {
    match refresh_token
        .map(str::trim)
        .filter(|token| !token.is_empty())
    {
        Some(refresh_token) => format!("{}...{}", access_token.trim(), refresh_token),
        None => access_token.trim().to_string(),
    }
}

fn is_authentication_failure(error: &ProviderError) -> bool {
    matches!(error, ProviderError::AuthRequired)
        || match error {
            ProviderError::Other(message) | ProviderError::Parse(message) => {
                is_authentication_message(message)
            }
            _ => false,
        }
}

fn is_authentication_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("401")
        || lower.contains("403")
        || lower.contains("unauthorized")
        || lower.contains("unauthenticated")
        || lower.contains("invalid credentials")
        || lower.contains("invalid token")
        || lower.contains("token expired")
        || lower.contains("expired token")
}

fn reset_description(date: DateTime<Utc>) -> String {
    let now = Utc::now();
    if date <= now {
        return "resets now".into();
    }
    let duration = date - now;
    let hours = duration.num_hours();
    let minutes = duration.num_minutes() % 60;
    if hours > 0 {
        format!("resets in {hours}h {minutes}m")
    } else {
        format!("resets in {minutes}m")
    }
}

fn deserialize_f64<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Number(n) => n
            .as_f64()
            .ok_or_else(|| serde::de::Error::custom("invalid number")),
        serde_json::Value::String(s) => s
            .parse::<f64>()
            .map_err(|_| serde::de::Error::custom("invalid number string")),
        _ => Ok(0.0),
    }
}

fn deserialize_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Number(n) => n
            .as_i64()
            .ok_or_else(|| serde::de::Error::custom("invalid timestamp")),
        serde_json::Value::String(s) => s
            .parse::<i64>()
            .map_err(|_| serde::de::Error::custom("invalid timestamp string")),
        _ => Ok(0),
    }
}

impl Default for StepFunProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for StepFunProvider {
    fn id(&self) -> ProviderId {
        ProviderId::StepFun
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        let region = Region::from_setting(ctx.api_region.as_deref());
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::OAuth => {
                let token = Self::token(ctx.api_key.as_deref(), region)?;
                Ok(ProviderFetchResult::new(
                    self.fetch_token(&token, region).await?,
                    "api",
                ))
            }
            SourceMode::Web | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn api_region_options(&self) -> &'static [ApiRegionOption] {
        REGIONS
    }

    fn default_api_region(&self) -> Option<&'static str> {
        Some(Region::China.setting_value())
    }

    fn dashboard_url_for_region(&self, region: &str) -> Option<String> {
        Some(dashboard_url_for_region(Some(region)).to_string())
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }

    fn env_auth_modes(
        &self,
        env: &std::collections::HashMap<String, String>,
        _config: EnvAuthConfig<'_>,
    ) -> Vec<&'static str> {
        let has_value = |name: &str| env.get(name).is_some_and(|value| !value.trim().is_empty());
        if STEPFUN_TOKEN_ENVS.iter().any(|name| has_value(name)) {
            vec!["manual_cookie"]
        } else {
            Vec::new()
        }
    }
}

fn resolve_token(
    explicit: Option<&str>,
    credential_target: &str,
    env_names: &[&str],
) -> Result<String, ProviderError> {
    if let Some(key) = explicit
        && !key.trim().is_empty()
    {
        return Ok(key.trim().to_string());
    }
    if let Ok(entry) = keyring::Entry::new(credential_target, "api_key")
        && let Ok(key) = entry.get_password()
        && !key.trim().is_empty()
    {
        return Ok(key);
    }
    for env in env_names {
        if let Ok(key) = std::env::var(env)
            && !key.trim().is_empty()
        {
            return Ok(key);
        }
    }
    Err(ProviderError::NotInstalled(format!(
        "StepFun token not found. Set {} in Preferences or environment.",
        env_names.join(" / ")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockito::{Matcher, Server};

    fn jwt(device_id: &str, app_id: Option<i64>) -> String {
        let claims = match app_id {
            Some(app_id) => format!(r#"{{"device_id":"{device_id}","app_id":{app_id}}}"#),
            None => format!(r#"{{"device_id":"{device_id}"}}"#),
        };
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims);
        format!("header.{payload}.signature")
    }

    fn context(token: &str, region: Option<&str>) -> FetchContext {
        FetchContext {
            source_mode: SourceMode::Auto,
            api_key: Some(token.to_string()),
            api_region: region.map(str::to_string),
            ..FetchContext::default()
        }
    }

    #[test]
    fn stepfun_snapshot_converts_left_rates_to_used_percent() {
        let response = StepFunRateLimitResponse {
            status: Some(1),
            code: None,
            message: None,
            desc: None,
            five_hour_usage_left_rate: Some(FlexibleNumber(0.25)),
            weekly_usage_left_rate: Some(FlexibleNumber(0.75)),
            five_hour_usage_reset_time: Some(FlexibleTimestamp(1_800_000_000)),
            weekly_usage_reset_time: Some(FlexibleTimestamp(1_800_000_000)),
            ..Default::default()
        };
        let snapshot = snapshot_from_response(&response, Some("Step Plan".into())).unwrap();
        assert_eq!(snapshot.primary.used_percent, 75.0);
        assert_eq!(snapshot.primary_label, None);
        assert_eq!(snapshot.secondary.unwrap().used_percent, 25.0);
    }

    fn snapshot_from_json(json: &str) -> Result<UsageSnapshot, ProviderError> {
        let response: StepFunRateLimitResponse = serde_json::from_str(json).unwrap();
        snapshot_from_response(&response, None)
    }

    #[test]
    fn stepfun_coding_plan_payload_keeps_window_labels_and_lanes() {
        let snapshot = snapshot_from_json(
            r#"{"status":1,"five_hour_usage_left_rate":0.99781543,"weekly_usage_left_rate":1,
                "five_hour_usage_reset_time":"1777528800","weekly_usage_reset_time":"1777852800",
                "plan_family":1}"#,
        )
        .unwrap();
        assert_eq!(snapshot.primary_label, None);
        assert_eq!(snapshot.primary.window_minutes, Some(300));
        assert_eq!(snapshot.secondary.unwrap().window_minutes, Some(10080));
    }

    #[test]
    fn stepfun_coding_plan_payload_still_requires_window_fields() {
        let error = snapshot_from_json(
            r#"{"status":1,"five_hour_usage_reset_time":"1777528800","plan_family":1}"#,
        )
        .unwrap_err();
        assert!(error.to_string().contains("five-hour"));
    }

    #[test]
    fn stepfun_credit_plan_with_reset_uses_monthly_window() {
        let snapshot = snapshot_from_json(
            r#"{"status":1,"five_hour_usage_left_rate":0,"weekly_usage_left_rate":0,
                "five_hour_usage_reset_time":"0","weekly_usage_reset_time":"0","plan_family":2,
                "plan_credit_rate_limit":{"subscription_credit_left_rate":0.75,
                "subscription_credit_reset_time":"1777528800","topup_credit_left_rate":0}}"#,
        )
        .unwrap();
        assert_eq!(snapshot.primary_label.as_deref(), Some("Credit"));
        assert!(snapshot.secondary.is_none());
        assert_eq!(snapshot.primary.used_percent, 25.0);
        assert_eq!(
            snapshot.primary.resets_at.map(|t| t.timestamp()),
            Some(1_777_528_800)
        );
        assert!(snapshot.primary.reset_description.is_some());
        let minutes = snapshot.primary.window_minutes.unwrap();
        assert!((28 * 1440..=31 * 1440).contains(&minutes));
    }

    #[test]
    fn stepfun_credit_plan_without_or_with_zero_reset_invents_no_reset() {
        for reset in ["", r#","subscription_credit_reset_time":"0""#] {
            let json = format!(
                r#"{{"status":1,"plan_credit_rate_limit":{{"subscription_credit_left_rate":0.4{reset}}}}}"#
            );
            let snapshot = snapshot_from_json(&json).unwrap();
            assert_eq!(snapshot.primary_label.as_deref(), Some("Credit"));
            assert_eq!(snapshot.primary.used_percent, 60.0);
            assert_eq!(snapshot.primary.resets_at, None);
            assert_eq!(snapshot.primary.reset_description, None);
            assert_eq!(snapshot.primary.window_minutes, None);
            assert!(snapshot.secondary.is_none());
        }
    }

    #[test]
    fn stepfun_credit_plan_weights_buckets_by_balance() {
        let snapshot = snapshot_from_json(
            r#"{"status":1,"plan_credit_rate_limit":{"subscription_credit_left_rate":0.9,
                "topup_credit_left_rate":0.9,"credit_buckets":[
                {"credit_total":"400000000","credit_residual":"100000000"},
                {"credit_total":100000000,"credit_residual":100000000}]}}"#,
        )
        .unwrap();
        // residual 200M of total 500M => 60% used, not derived from the rates.
        assert!((snapshot.primary.used_percent - 60.0).abs() < 1e-9);
    }

    #[test]
    fn stepfun_credit_plan_falls_back_to_rates_when_buckets_are_unsound() {
        let snapshot = snapshot_from_json(
            r#"{"status":1,"plan_credit_rate_limit":{"topup_credit_left_rate":0.5,
                "credit_buckets":[{"credit_total":10,"credit_residual":20}]}}"#,
        )
        .unwrap();
        assert_eq!(snapshot.primary.used_percent, 50.0);
        let snapshot = snapshot_from_json(
            r#"{"status":1,"plan_credit_rate_limit":{"subscription_credit_left_rate":0.8,
                "topup_credit_left_rate":0.1}}"#,
        )
        .unwrap();
        assert!((snapshot.primary.used_percent - 20.0).abs() < 1e-9);
    }

    #[test]
    fn stepfun_credit_family_without_balance_has_no_quota_window() {
        let snapshot = snapshot_from_json(
            r#"{"status":1,"plan_family":2,"five_hour_usage_reset_time":"0",
                "weekly_usage_reset_time":"0"}"#,
        )
        .unwrap();
        assert!(snapshot.primary.is_informational);
        assert_eq!(snapshot.primary_label.as_deref(), Some("Credit"));
        assert!(snapshot.secondary.is_none());
    }

    #[test]
    fn stepfun_live_window_wins_over_credit_family() {
        let snapshot = snapshot_from_json(
            r#"{"status":1,"plan_family":2,"five_hour_usage_left_rate":0.5,
                "weekly_usage_left_rate":0.5,"five_hour_usage_reset_time":"1777528800",
                "weekly_usage_reset_time":"1777852800",
                "plan_credit_rate_limit":{"subscription_credit_left_rate":0.1}}"#,
        )
        .unwrap();
        assert_eq!(snapshot.primary_label, None);
        assert!(snapshot.secondary.is_some());
    }

    #[test]
    fn stepfun_token_parts_extract_cookie_and_refresh_token() {
        let parts = token_parts("Cookie: Oasis-Token=access...refresh; Oasis-Webid=abc");
        assert_eq!(parts.access_token, "access");
        assert_eq!(parts.refresh_token.as_deref(), Some("refresh"));
        assert_eq!(
            combined_token("new-access", Some("new-refresh")),
            "new-access...new-refresh"
        );
    }

    #[test]
    fn stepfun_authentication_messages_are_actionable() {
        assert!(is_authentication_message("token expired"));
        assert!(is_authentication_message("HTTP 401"));
        assert!(!is_authentication_message("rate limit"));
    }

    #[test]
    fn regions_expose_gateway_hosts_app_ids_and_dashboards() {
        assert_eq!(Region::from_setting(Some("intl")), Region::International);
        assert_eq!(Region::from_setting(Some(" INTL ")), Region::International);
        assert_eq!(Region::from_setting(Some("cn")), Region::China);
        assert_eq!(Region::from_setting(Some("other")), Region::China);
        assert_eq!(Region::from_setting(None), Region::China);
        assert_eq!(Region::China.host(), "platform.stepfun.com");
        assert_eq!(Region::International.host(), "platform.stepfun.ai");
        assert_eq!(Region::China.app_id(), "10300");
        assert_eq!(Region::International.app_id(), "20700");
        assert_eq!(Region::China.setting_value(), "cn");
        assert_eq!(Region::International.setting_value(), "intl");
        assert_eq!(Region::China.credential_target(), "codexbar-stepfun");
        assert_eq!(
            Region::International.credential_target(),
            "codexbar-stepfun-intl"
        );
        assert_eq!(
            Region::China.dashboard_url(),
            "https://platform.stepfun.com/plan-usage"
        );
        assert_eq!(
            Region::International.dashboard_url(),
            "https://platform.stepfun.ai/plan-usage"
        );
        assert_eq!(
            dashboard_url_for_region(None),
            "https://platform.stepfun.com/plan-usage"
        );
        assert_eq!(
            dashboard_url_for_region(Some("intl")),
            "https://platform.stepfun.ai/plan-usage"
        );

        let provider = StepFunProvider::new();
        assert_eq!(
            provider.url(Region::China, STEPFUN_RATE_LIMIT_PATH),
            "https://platform.stepfun.com/api/step.openapi.devcenter.Dashboard/QueryStepPlanRateLimit"
        );
        assert_eq!(
            provider.url(Region::International, STEPFUN_PLAN_STATUS_PATH),
            "https://platform.stepfun.ai/api/step.openapi.devcenter.Dashboard/GetStepPlanStatus"
        );
        assert_eq!(
            provider.url(Region::International, STEPFUN_REFRESH_TOKEN_PATH),
            "https://platform.stepfun.ai/passport/proto.api.passport.v1.PassportService/RefreshToken"
        );
        assert_eq!(provider.default_api_region(), Some("cn"));
        assert_eq!(
            provider
                .api_region_options()
                .iter()
                .map(|option| option.value)
                .collect::<Vec<_>>(),
            vec!["cn", "intl"]
        );
        assert_eq!(
            provider
                .api_region_options()
                .iter()
                .map(|option| option.label_key)
                .collect::<Vec<_>>(),
            vec![
                LocaleKey::RegionStepFunChina,
                LocaleKey::RegionStepFunInternational
            ]
        );
        assert_eq!(
            provider.dashboard_url_for_region("").as_deref(),
            Some("https://platform.stepfun.com/plan-usage")
        );
        assert_eq!(
            provider.dashboard_url_for_region("cn").as_deref(),
            Some("https://platform.stepfun.com/plan-usage")
        );
        assert_eq!(
            provider.dashboard_url_for_region("intl").as_deref(),
            Some("https://platform.stepfun.ai/plan-usage")
        );
    }

    #[test]
    fn token_claims_pick_the_web_id_and_reject_the_other_region() {
        let intl = jwt("fixture-device", Some(20700));
        assert_eq!(
            web_id_for_token(&intl, Region::International).unwrap(),
            "fixture-device"
        );
        match web_id_for_token(&intl, Region::China).unwrap_err() {
            ProviderError::Other(message) => assert_eq!(message, REGION_MISMATCH),
            other => panic!("unexpected error: {other:?}"),
        }

        // The refresh half wins; a string app_id matches too; padding is tolerated.
        let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"device_id":"refresh-device","app_id":"10300"}"#);
        let padded = format!("{claims}==");
        let access = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(r#"{"device_id":"access-device"}"#);
        let pair = format!("header.{access}.signature...header.{padded}.signature");
        assert_eq!(
            web_id_for_token(&pair, Region::China).unwrap(),
            "refresh-device"
        );

        let no_device = jwt("", Some(10300));
        assert_eq!(
            web_id_for_token(&no_device, Region::China).unwrap(),
            STEPFUN_WEB_ID
        );
        assert_eq!(STEPFUN_WEB_ID, "c8a1002d2c457e758785a9979832217c7c0b884c");
    }

    #[test]
    fn stepfun_top_level_credit_fields_drive_credit_plan() {
        let snapshot = snapshot_from_json(
            r#"{"status":1,"plan_family":2,"subscription_credit_left_rate":0.25,
                "subscription_credit_reset_time":"1777528800"}"#,
        )
        .unwrap();
        assert_eq!(snapshot.primary_label.as_deref(), Some("Credit"));
        assert_eq!(snapshot.primary.used_percent, 75.0);
        assert_eq!(
            snapshot.primary.resets_at.map(|t| t.timestamp()),
            Some(1_777_528_800)
        );

        let snapshot = snapshot_from_json(
            r#"{"status":1,"subscription_credit_left_rate":0.25,
                "subscription_credit_reset_time":"1777528800",
                "plan_credit_rate_limit":{"subscription_credit_left_rate":0.75,
                "subscription_credit_reset_time":"1777852800"}}"#,
        )
        .unwrap();
        assert_eq!(snapshot.primary.used_percent, 25.0);
        assert_eq!(
            snapshot.primary.resets_at.map(|t| t.timestamp()),
            Some(1_777_852_800)
        );
    }

    #[tokio::test]
    async fn international_token_refreshes_and_reads_usage_on_the_international_gateway() {
        let mut server = Server::new_async().await;
        let token_jwt = jwt("fixture-device", Some(20700));
        let first = server
            .mock("POST", STEPFUN_RATE_LIMIT_PATH)
            .match_header("oasis-appid", "20700")
            .match_header("oasis-webid", "fixture-device")
            .with_status(401)
            .with_body("{}")
            .expect(1)
            .create_async()
            .await;
        let retry = server
            .mock("POST", STEPFUN_RATE_LIMIT_PATH)
            .match_header("oasis-appid", "20700")
            .match_header("oasis-webid", "fixture-device")
            .match_header(
                "cookie",
                Matcher::Regex("Oasis-Webid=fixture-device".into()),
            )
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"status":1,"plan_family":2,"subscription_credit_left_rate":0.25}"#)
            .expect(1)
            .create_async()
            .await;
        let refresh = server
            .mock("POST", STEPFUN_REFRESH_TOKEN_PATH)
            .match_header("oasis-appid", "20700")
            .match_header("oasis-webid", "fixture-device")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(format!(
                r#"{{"accessToken":{{"raw":"new"}},"refreshToken":{{"raw":"{token_jwt}"}}}}"#
            ))
            .expect(1)
            .create_async()
            .await;
        let plan_status = server
            .mock("POST", STEPFUN_PLAN_STATUS_PATH)
            .match_header("oasis-appid", "20700")
            .match_header("oasis-webid", "fixture-device")
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(r#"{"status":1,"subscription":{"name":"Plus"}}"#)
            .expect(1)
            .create_async()
            .await;

        let provider = StepFunProvider::with_base_url(&server.url());
        let result = provider
            .fetch_usage(&context(&format!("old...{token_jwt}"), Some("intl")))
            .await
            .unwrap();

        first.assert_async().await;
        retry.assert_async().await;
        refresh.assert_async().await;
        plan_status.assert_async().await;
        assert_eq!(result.usage.primary.used_percent, 75.0);
        assert_eq!(result.usage.primary_label.as_deref(), Some("Credit"));
        assert_eq!(result.usage.login_method.as_deref(), Some("Plus"));
        assert_eq!(result.source_label, "api");
    }

    #[tokio::test]
    async fn token_for_the_other_region_fails_without_any_request() {
        let mut server = Server::new_async().await;
        let never = server
            .mock("POST", Matcher::Any)
            .expect(0)
            .create_async()
            .await;
        let provider = StepFunProvider::with_base_url(&server.url());
        let token = format!("access...{}", jwt("fixture-device", Some(20700)));
        for region in [None, Some("cn")] {
            let error = provider
                .fetch_usage(&context(&token, region))
                .await
                .unwrap_err();
            match error {
                ProviderError::Other(message) => assert_eq!(message, REGION_MISMATCH),
                other => panic!("unexpected error: {other:?}"),
            }
        }
        never.assert_async().await;
    }
}

#[cfg(test)]
mod env_auth_modes_tests {
    use super::*;

    #[test]
    fn env_auth_modes_stepfun() {
        let provider = StepFunProvider::new();
        let config = EnvAuthConfig {
            api_region: None,
            cookie_source: "auto",
        };
        let stepfun =
            std::collections::HashMap::from([("STEPFUN_TOKEN".to_string(), "fixture".to_string())]);
        assert_eq!(
            provider.env_auth_modes(&stepfun, config),
            vec!["manual_cookie"]
        );
        let stepfun_username = std::collections::HashMap::from([(
            "STEPFUN_USERNAME".to_string(),
            "fixture".to_string(),
        )]);
        assert!(
            provider
                .env_auth_modes(&stepfun_username, config)
                .is_empty()
        );
    }
}
