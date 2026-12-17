//! NanoGPT provider implementation
//!
//! Fetches usage data from NanoGPT's REST API
//! Requires API key for authentication

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, ProviderMetadata,
    RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::http_util::StatusPolicy;

/// NanoGPT API base URL
const NANOGPT_API_BASE: &str = "https://nano-gpt.com/api/subscription/v1";

/// Windows Credential Manager target for NanoGPT API token
const NANOGPT_CREDENTIAL_TARGET: &str = "codexbar-nanogpt";

/// NanoGPT subscription usage response
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageResponse {
    active: bool,
    limits: UsageLimits,
    #[serde(default)]
    enforce_daily_limit: bool,
    period: BillingPeriod,
    #[serde(default)]
    daily: Option<UsageMetric>,
    #[serde(default)]
    monthly: Option<UsageMetric>,
    state: String,
    grace_until: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageLimits {
    #[serde(default)]
    daily: Option<f64>,
    #[serde(default)]
    monthly: f64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageMetric {
    used: f64,
    remaining: f64,
    percent_used: f64,
    reset_at: i64, // Millisecond epoch
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BillingPeriod {
    #[serde(default)]
    current_period_end: String,
}

impl NanoGPTProvider {
    pub fn new() -> Self {
        Self {
            metadata: ProviderMetadata {
                id: ProviderId::NanoGPT,
                display_name: "NanoGPT",
                session_label: "Daily",
                weekly_label: "Monthly",
                supports_opus: false,
                supports_credits: false,
                default_enabled: false,
                is_primary: false,
                dashboard_url: Some("https://nano-gpt.com/usage"),
                status_page_url: None,
                tertiary_label_key: None,
            },
        }
    }

    /// Get API token from ctx, Windows Credential Manager, or env
    fn get_api_token(api_key: Option<&str>) -> Result<String, ProviderError> {
        if let Some(key) = api_key
            && !key.is_empty()
        {
            return Ok(key.to_string());
        }

        keyring::Entry::new(NANOGPT_CREDENTIAL_TARGET, "api_token")
            .and_then(|entry| entry.get_password())
            .or_else(|_| std::env::var("NANOGPT_API_KEY"))
            .map_err(|_| {
                ProviderError::NotInstalled(
                    "NanoGPT API key not found. Set in Preferences → Providers or NANOGPT_API_KEY environment variable.".to_string(),
                )
            })
    }

    /// Convert millisecond epoch to DateTime<Utc>
    fn ms_to_datetime(ms: i64) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp_millis(ms)
    }

    fn usage_snapshot_from_response(usage: UsageResponse) -> Result<UsageSnapshot, ProviderError> {
        if !usage.active {
            return Err(ProviderError::AuthRequired);
        }

        // NanoGPT documents these as usage units, not tokens or dollars. Live
        // responses may omit either usage block, so use whichever one exists.
        let monthly_window = usage
            .monthly
            .as_ref()
            .map(|monthly| Self::window_from_metric(monthly, usage.limits.monthly));
        let daily_window = usage
            .daily
            .as_ref()
            .map(|daily| Self::window_from_metric(daily, usage.limits.daily.unwrap_or_default()));

        let period_note = if let Some(grace_until) = usage.grace_until.as_deref() {
            format!("{} until {}", usage.state, grace_until)
        } else if !usage.period.current_period_end.is_empty() {
            format!("{} until {}", usage.state, usage.period.current_period_end)
        } else if usage.enforce_daily_limit {
            format!("{:.0} monthly units", usage.limits.monthly)
        } else {
            usage.state
        };

        let usage = match (daily_window, monthly_window) {
            (Some(daily_window), Some(monthly_window)) => {
                UsageSnapshot::new(daily_window).with_secondary(monthly_window)
            }
            (Some(daily_window), None) => UsageSnapshot::new(daily_window),
            (None, Some(monthly_window)) => UsageSnapshot::new(monthly_window),
            (None, None) => {
                return Err(ProviderError::Parse(
                    "NanoGPT response did not include daily or monthly usage".to_string(),
                ));
            }
        };

        Ok(usage.with_login_method(period_note))
    }

    fn window_from_metric(metric: &UsageMetric, limit: f64) -> RateWindow {
        let mut window = RateWindow::new((metric.percent_used * 100.0).clamp(0.0, 100.0));
        if let Some(reset_at) = Self::ms_to_datetime(metric.reset_at) {
            window.resets_at = Some(reset_at);
        }
        if limit > 0.0 {
            window.reset_description = Some(format!("{:.0}/{:.0} units", metric.used, limit));
        } else {
            window.reset_description = Some(format!(
                "{:.0} used, {:.0} remaining",
                metric.used, metric.remaining
            ));
        }
        window
    }

    /// Fetch usage from NanoGPT API
    async fn fetch_usage_api(&self, ctx: &FetchContext) -> Result<UsageSnapshot, ProviderError> {
        let api_key = Self::get_api_token(ctx.api_key.as_deref())?;

        let client = crate::core::credentialed_http_client_builder()
            .timeout(std::time::Duration::from_secs(ctx.web_timeout))
            .build()
            .map_err(|e| ProviderError::Other(e.to_string()))?;

        let resp = client
            .get(format!("{}/usage", NANOGPT_API_BASE))
            .header("Authorization", format!("Bearer {}", api_key))
            .header("Accept", "application/json")
            .send()
            .await?;

        StatusPolicy::auth_401("NanoGPT API").check(resp.status())?;

        let response_text = resp
            .text()
            .await
            .map_err(|e| ProviderError::Other(e.to_string()))?;

        let usage: UsageResponse = serde_json::from_str(&response_text)
            .map_err(|e| ProviderError::Parse(format!("Failed to parse usage response: {}", e)))?;

        Self::usage_snapshot_from_response(usage)
    }
}

/// NanoGPT provider
pub struct NanoGPTProvider {
    metadata: ProviderMetadata,
}

impl Default for NanoGPTProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for NanoGPTProvider {
    fn id(&self) -> ProviderId {
        ProviderId::NanoGPT
    }

    fn metadata(&self) -> &ProviderMetadata {
        &self.metadata
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching NanoGPT usage");

        match ctx.source_mode {
            SourceMode::Auto | SourceMode::OAuth => {
                let usage = self.fetch_usage_api(ctx).await?;
                Ok(ProviderFetchResult::new(usage, "api"))
            }
            SourceMode::Web | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }

    fn supports_web(&self) -> bool {
        false
    }

    fn supports_cli(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// The documented response with both daily and monthly usage.
    fn documented() -> Value {
        json!({
            "active": true,
            "limits": {
                "daily": 5000.0,
                "monthly": 60000.0
            },
            "enforceDailyLimit": true,
            "daily": {
                "used": 125.0,
                "remaining": 4875.0,
                "percentUsed": 0.025,
                "resetAt": 1738540800000_i64
            },
            "monthly": {
                "used": 3000.0,
                "remaining": 57000.0,
                "percentUsed": 0.05,
                "resetAt": 1739404800000_i64
            },
            "period": {
                "currentPeriodEnd": "2025-02-13T23:59:59.000Z"
            },
            "state": "active",
            "graceUntil": null
        })
    }

    fn without(mut value: Value, keys: &[&str]) -> Value {
        for key in keys {
            match key.split_once('.') {
                Some((parent, child)) => value[parent].as_object_mut().unwrap().remove(child),
                None => value.as_object_mut().unwrap().remove(*key),
            };
        }
        value
    }

    fn parse(value: Value) -> Result<UsageSnapshot, ProviderError> {
        let response: UsageResponse =
            serde_json::from_value(value).expect("response should deserialize");
        NanoGPTProvider::usage_snapshot_from_response(response)
    }

    #[test]
    fn parses_documented_daily_and_monthly_usage() {
        let usage = parse(documented()).expect("documented response should parse");

        assert!((usage.primary.used_percent - 2.5).abs() < 0.0001);
        assert_eq!(
            usage.primary.reset_description.as_deref(),
            Some("125/5000 units")
        );

        let secondary = usage.secondary.expect("monthly usage should be present");
        assert!((secondary.used_percent - 5.0).abs() < 0.0001);
        assert_eq!(
            secondary.reset_description.as_deref(),
            Some("3000/60000 units")
        );
        assert_eq!(
            usage.login_method.as_deref(),
            Some("active until 2025-02-13T23:59:59.000Z")
        );
    }

    #[test]
    fn parses_monthly_usage_when_daily_is_missing() {
        let mut value = without(documented(), &["limits.daily", "daily"]);
        value["enforceDailyLimit"] = json!(false);
        let usage = parse(value).expect("monthly-only response should parse");

        assert!((usage.primary.used_percent - 5.0).abs() < 0.0001);
        assert_eq!(
            usage.primary.reset_description.as_deref(),
            Some("3000/60000 units")
        );
        assert!(
            usage.secondary.is_none(),
            "daily usage should not be synthesized when the API omits it"
        );
        assert_eq!(
            usage.login_method.as_deref(),
            Some("active until 2025-02-13T23:59:59.000Z")
        );
    }

    #[test]
    fn parses_daily_usage_when_monthly_is_missing() {
        let value = without(documented(), &["limits.monthly", "monthly"]);
        let usage = parse(value).expect("daily-only response should parse");

        assert!((usage.primary.used_percent - 2.5).abs() < 0.0001);
        assert_eq!(
            usage.primary.reset_description.as_deref(),
            Some("125/5000 units")
        );
        assert!(
            usage.secondary.is_none(),
            "monthly usage should not be synthesized when the API omits it"
        );
    }

    #[test]
    fn api_status_messages_are_pinned() {
        use crate::providers::http_util::{StatusPolicy, status_outcome};
        let policy = StatusPolicy::auth_401("NanoGPT API");
        assert_eq!(status_outcome(&policy, 200), "ok");
        assert_eq!(status_outcome(&policy, 401), "auth");
        assert_eq!(
            status_outcome(&policy, 403),
            "NanoGPT API returned status 403 Forbidden"
        );
    }

    #[test]
    fn inactive_subscription_requires_auth() {
        let mut value = documented();
        value["active"] = json!(false);
        value["state"] = json!("inactive");
        for (window, limit) in [("daily", 5000.0), ("monthly", 60000.0)] {
            value[window]["used"] = json!(0.0);
            value[window]["remaining"] = json!(limit);
            value[window]["percentUsed"] = json!(0.0);
        }

        let err = parse(value).expect_err("inactive subscription should require auth");
        assert!(matches!(err, ProviderError::AuthRequired));
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::string::string_regex;
    use serde_json::{Map, Value, json};

    /// The four wire fields of a NanoGPT `daily`/`monthly` usage block.
    #[derive(Debug, Clone)]
    struct MetricSpec {
        used: f64,
        remaining: f64,
        percent_used: f64,
        reset_at: i64,
    }

    /// Whether a usage block key is absent, JSON null, or an object — live
    /// responses omit either block.
    #[derive(Debug, Clone)]
    enum UsageBlock {
        Absent,
        Null,
        Present(MetricSpec),
    }

    /// Everything `usage_snapshot_from_response` reads from the wire.
    #[derive(Debug, Clone)]
    struct Case {
        active: bool,
        enforce_daily_limit: bool,
        limits_daily: Option<f64>,
        limits_monthly: f64,
        period_end: String,
        state: String,
        grace_until: Option<String>,
        daily: UsageBlock,
        monthly: UsageBlock,
    }

    fn metric_spec() -> impl Strategy<Value = MetricSpec> {
        (
            -1.0e6f64..=1.0e9,
            -1.0e6f64..=1.0e9,
            -10.0f64..=10.0,
            any::<i64>(),
        )
            .prop_map(|(used, remaining, percent_used, reset_at)| MetricSpec {
                used,
                remaining,
                percent_used,
                reset_at,
            })
    }

    fn usage_block() -> impl Strategy<Value = UsageBlock> {
        prop_oneof![
            2 => Just(UsageBlock::Absent),
            2 => Just(UsageBlock::Null),
            6 => metric_spec().prop_map(UsageBlock::Present),
        ]
    }

    fn text() -> impl Strategy<Value = String> {
        string_regex("[ -~]{0,60}").expect("valid text regex")
    }

    fn case_strategy() -> impl Strategy<Value = Case> {
        (
            any::<bool>(),
            any::<bool>(),
            prop::option::of(-1.0e3f64..=1.0e9),
            -1.0e3f64..=1.0e9,
            text(),
            text(),
            prop::option::of(text()),
            usage_block(),
            usage_block(),
        )
            .prop_map(
                |(
                    active,
                    enforce_daily_limit,
                    limits_daily,
                    limits_monthly,
                    period_end,
                    state,
                    grace_until,
                    daily,
                    monthly,
                )| Case {
                    active,
                    enforce_daily_limit,
                    limits_daily,
                    limits_monthly,
                    period_end,
                    state,
                    grace_until,
                    daily,
                    monthly,
                },
            )
    }

    fn metric_json(metric: &MetricSpec) -> Value {
        json!({
            "used": metric.used,
            "remaining": metric.remaining,
            "percentUsed": metric.percent_used,
            "resetAt": metric.reset_at,
        })
    }

    fn response_json(case: &Case) -> Value {
        let mut limits = Map::new();
        limits.insert(
            "daily".to_string(),
            case.limits_daily.map_or(Value::Null, |v| json!(v)),
        );
        limits.insert("monthly".to_string(), json!(case.limits_monthly));

        let mut response = Map::new();
        response.insert("active".to_string(), json!(case.active));
        response.insert("limits".to_string(), Value::Object(limits));
        response.insert(
            "enforceDailyLimit".to_string(),
            json!(case.enforce_daily_limit),
        );
        response.insert(
            "period".to_string(),
            json!({ "currentPeriodEnd": case.period_end }),
        );
        response.insert("state".to_string(), json!(case.state));
        response.insert(
            "graceUntil".to_string(),
            case.grace_until
                .clone()
                .map_or(Value::Null, |grace| json!(grace)),
        );
        for (key, block) in [("daily", &case.daily), ("monthly", &case.monthly)] {
            match block {
                UsageBlock::Absent => {}
                UsageBlock::Null => {
                    response.insert(key.to_string(), Value::Null);
                }
                UsageBlock::Present(metric) => {
                    response.insert(key.to_string(), metric_json(metric));
                }
            }
        }
        Value::Object(response)
    }

    fn present_metric(block: &UsageBlock) -> Option<&MetricSpec> {
        match block {
            UsageBlock::Present(metric) => Some(metric),
            _ => None,
        }
    }

    fn expected_percent(percent_used: f64) -> f64 {
        (percent_used * 100.0).clamp(0.0, 100.0)
    }

    proptest! {
        /// B267 (0.38.3): "Fix NanoGPT usage parsing when the API omits the
        /// monthly usage block" — for any daily/monthly presence combination
        /// the response parses iff at least one block is present, the daily
        /// block stays primary when present, and the monthly block becomes
        /// the secondary only when both are present.
        #[test]
        fn response_parses_iff_a_usage_block_is_present(case in case_strategy()) {
            let daily = present_metric(&case.daily);
            let monthly = present_metric(&case.monthly);
            let response: UsageResponse = serde_json::from_value(response_json(&case))
                .expect("generated response should always deserialize");
            let result = NanoGPTProvider::usage_snapshot_from_response(response);

            if !case.active {
                prop_assert!(matches!(result, Err(ProviderError::AuthRequired)));
            } else if daily.is_none() && monthly.is_none() {
                prop_assert!(matches!(result, Err(ProviderError::Parse(_))));
            } else {
                let usage = result.expect("a present usage block should parse");
                let primary_metric = daily.or(monthly).expect("a usage block is present");
                prop_assert!(
                    (usage.primary.used_percent - expected_percent(primary_metric.percent_used))
                        .abs()
                        < 1e-9,
                    "primary percent {} for {:?}",
                    usage.primary.used_percent,
                    primary_metric.percent_used
                );
                // The monthly block is the secondary window only when both
                // blocks are present; daily alone or monthly alone stays
                // single-windowed.
                let secondary_metric = if daily.is_some() { monthly } else { None };
                match secondary_metric {
                    Some(metric) => {
                        let secondary = usage
                            .secondary
                            .as_ref()
                            .expect("monthly block should be the secondary window");
                        prop_assert!(
                            (secondary.used_percent - expected_percent(metric.percent_used))
                                .abs()
                                < 1e-9,
                            "secondary percent {} for {:?}",
                            secondary.used_percent,
                            metric.percent_used
                        );
                    }
                    None => prop_assert!(usage.secondary.is_none()),
                }
            }
        }
    }
}
