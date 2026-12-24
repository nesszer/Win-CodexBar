//! Helmcode Cloud and NaN Builders dashboard quota provider.

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::time::Duration;

use crate::browser::cookies::CookieRequestScope;
use crate::browser::session_scan::{BrowserCookieStore, SystemCookieStore};
use crate::core::{
    CostSnapshot, FetchContext, Provider, ProviderDisplayDetail, ProviderError,
    ProviderFetchResult, ProviderId, RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{BoundedBodyError, format, read_bounded_response};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
/// Upstream lists this many models per credit detail section.
const MAX_CREDIT_MODEL_ROWS: usize = 20;
/// Upstream's value for a credit figure the plan does not report.
const NOT_REPORTED: &str = "—";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tenant {
    Helmcode,
    NanBuilders,
}

impl Tenant {
    fn cookie_scope(self) -> CookieRequestScope {
        match self {
            Self::Helmcode => CookieRequestScope {
                scan_domain: "helmcode.com",
                host: "cloud-api.helmcode.com",
            },
            Self::NanBuilders => CookieRequestScope {
                scan_domain: "nan.builders",
                host: "cloud-api.nan.builders",
            },
        }
    }

    fn domain(self) -> &'static str {
        match self {
            Self::Helmcode => "helmcode.com",
            Self::NanBuilders => "nan.builders",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Helmcode => "Helmcode Cloud",
            Self::NanBuilders => "NaN Builders",
        }
    }
    fn api(self) -> String {
        format!("https://cloud-api.{}", self.domain())
    }
    fn origin(self) -> String {
        format!("https://cloud.{}", self.domain())
    }
}

/// How a dashboard request treats a missing or failed response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Need {
    /// Every failure is an error.
    Required,
    /// Like `Required`, except HTTP 404 means the tenant has no such endpoint.
    MissingAllowed,
    /// Every failure means absent, so the quota never depends on it.
    Optional,
}

/// `/api/usage/credits` for a tenant metered in credits (upstream #5044).
#[derive(Debug, Clone, PartialEq)]
struct CreditPlan {
    allowance: f64,
    used: f64,
    period_start: Option<DateTime<Utc>>,
    period_end: Option<DateTime<Utc>>,
    models: Vec<CreditModel>,
    pack: Option<f64>,
    frozen: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct CreditModel {
    name: String,
    used: Option<f64>,
    credits_per_million_tokens: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
struct ModelQuota {
    name: String,
    cap: f64,
    used: f64,
    credit: f64,
    window_hours: Option<u32>,
    resets_at: Option<DateTime<Utc>>,
}

pub struct HelmcodeProvider {
    client: Client,
    #[cfg(test)]
    api_base_override: Option<String>,
}

impl HelmcodeProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap_or_else(|_| Client::new()),
            #[cfg(test)]
            api_base_override: None,
        }
    }

    fn api_base(&self, tenant: Tenant) -> String {
        #[cfg(test)]
        if let Some(api_base) = &self.api_base_override {
            return api_base.trim_end_matches('/').to_string();
        }
        tenant.api()
    }

    async fn fetch_web(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        self.fetch_web_from(ctx, SystemCookieStore).await
    }

    async fn fetch_web_from<S: BrowserCookieStore + Copy>(
        &self,
        ctx: &FetchContext,
        store: S,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let manual_tenant = ctx
            .workspace_id
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case("nanBuilders"));
        let candidates = if ctx.manual_cookie_header.is_some() {
            vec![if manual_tenant {
                Tenant::NanBuilders
            } else {
                Tenant::Helmcode
            }]
        } else {
            vec![Tenant::Helmcode, Tenant::NanBuilders]
        };
        let mut rejected = false;
        for tenant in candidates {
            if let Some(raw) = ctx.manual_cookie_header.as_deref() {
                let cookie = crate::providers::normalize_cookie_header(raw)
                    .ok_or(ProviderError::NoCookies)?;
                match self.fetch_tenant(tenant, &cookie).await {
                    Ok(result) => return Ok(result),
                    Err(ProviderError::AuthRequired) => rejected = true,
                    Err(error) => return Err(error),
                }
                continue;
            }
            // A signed-out browser session moves on to the next browser.
            let mut sessions = crate::providers::browser_cookie_request_sessions_from(
                store,
                ctx,
                tenant.cookie_scope(),
            );
            for cookie in sessions.by_ref() {
                match self.fetch_tenant(tenant, &cookie).await {
                    Ok(result) => return Ok(result),
                    Err(ProviderError::AuthRequired) => rejected = true,
                    Err(error) => return Err(error),
                }
            }
        }
        if rejected {
            Err(ProviderError::AuthRequired)
        } else {
            Err(ProviderError::NotInstalled(
                "Sign in to cloud.helmcode.com or cloud.nan.builders, or paste a Cookie header."
                    .into(),
            ))
        }
    }

    async fn fetch_tenant(
        &self,
        tenant: Tenant,
        cookie: &str,
    ) -> Result<ProviderFetchResult, ProviderError> {
        // Only an absent or explicitly disabled credit plan permits the legacy
        // token quotas, which a credit-metered tenant no longer updates.
        let credit_plan = self
            .get(tenant, cookie, "/api/usage/credits", Need::MissingAllowed)
            .await?;
        if let Some(plan) = credit_plan
            .as_ref()
            .map(parse_credit_plan)
            .transpose()?
            .flatten()
        {
            return Ok(credit_plan_result(tenant, &plan));
        }
        let quota_request = self.get(tenant, cookie, "/api/usage/quota", Need::Required);
        let billing_request = self.get(tenant, cookie, "/api/billing", Need::Optional);
        let (quota_result, billing_result) = tokio::join!(quota_request, billing_request);

        let quota = quota_result?.ok_or_else(|| parse_failure("quota"))?;
        let billing = billing_result?;
        let premium = billing
            .as_ref()
            .and_then(|value| value.get("subscription"))
            .and_then(|value| value.get("premium"))
            .and_then(Value::as_bool)
            == Some(true);
        let mut models = parse_models(&quota, premium)?;
        models.sort_by(|a, b| {
            (b.used / b.cap)
                .partial_cmp(&(a.used / a.cap))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.name.cmp(&b.name))
        });
        let credits = if tenant == Tenant::Helmcode {
            self.get(tenant, cookie, "/api/billing/credits", Need::Optional)
                .await?
        } else {
            None
        };
        let primary = models
            .first()
            .map(model_window)
            .unwrap_or_else(|| RateWindow::informational("No active model quota"));
        let mut usage = UsageSnapshot::new(primary)
            .with_organization(tenant.name())
            .with_login_method("Dashboard session");
        for model in models.iter().skip(1) {
            usage = usage.with_extra_rate_window(
                format!("helmcode-{}", model.name),
                model.name.clone(),
                model_window(model),
            );
        }
        let mut result = ProviderFetchResult::new(usage, "web");
        if let Some(cost) = credits.as_ref().and_then(credits_cost) {
            result = result.with_cost(cost);
        }
        Ok(result)
    }

    async fn get(
        &self,
        tenant: Tenant,
        cookie: &str,
        path: &str,
        need: Need,
    ) -> Result<Option<Value>, ProviderError> {
        let optional = need == Need::Optional;
        let request_timeout = Duration::from_secs(if optional { 2 } else { 8 });
        let response = match self
            .client
            .get(format!("{}{path}", self.api_base(tenant)))
            .header("Cookie", cookie)
            .header("Origin", tenant.origin())
            .header("Referer", format!("{}/dashboard", tenant.origin()))
            .timeout(request_timeout)
            .send()
            .await
        {
            Ok(response) => response,
            Err(_) if optional => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let status = response.status();
        if (optional && status != StatusCode::OK)
            || (need == Need::MissingAllowed && status == StatusCode::NOT_FOUND)
        {
            return Ok(None);
        }
        if status == StatusCode::UNAUTHORIZED
            || status == StatusCode::FORBIDDEN
            || status.is_redirection()
        {
            return Err(ProviderError::AuthRequired);
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return Err(ProviderError::Other("Helmcode rate limit reached.".into()));
        }
        if status == StatusCode::REQUEST_TIMEOUT || status.is_server_error() {
            return Err(ProviderError::Other(
                "Helmcode dashboard is unavailable.".into(),
            ));
        }
        if !status.is_success() {
            return Err(ProviderError::Other(format!(
                "Helmcode dashboard returned HTTP {status}."
            )));
        }
        let body = match read_bounded_response(response, MAX_RESPONSE_BYTES).await {
            Ok(body) => body,
            Err(_) if optional => return Ok(None),
            Err(error) => {
                return Err(parse_failure(match error {
                    BoundedBodyError::TooLarge => "response too large",
                    BoundedBodyError::Read(_) => "invalid JSON",
                }));
            }
        };
        let value: Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) if optional => return Ok(None),
            Err(_) => return Err(parse_failure("invalid JSON")),
        };
        if optional && !value.is_object() {
            return Ok(None);
        }
        Ok(Some(value))
    }
}

impl Default for HelmcodeProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for HelmcodeProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Helmcode
    }
    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => self.fetch_web(ctx).await,
            SourceMode::OAuth | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }
    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }
    fn supports_web(&self) -> bool {
        true
    }
    fn cookie_request_scope(&self) -> Option<CookieRequestScope> {
        Some(Tenant::Helmcode.cookie_scope())
    }
    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }
}

fn parse_models(quota: &Value, premium: bool) -> Result<Vec<ModelQuota>, ProviderError> {
    let object = quota
        .as_object()
        .ok_or_else(|| parse_failure("quota object"))?;
    let period_start = object
        .get("periodStart")
        .and_then(Value::as_str)
        .ok_or_else(|| parse_failure("periodStart"))?;
    let fallback = monthly_reset_fallback(period_start);
    let models = object
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| parse_failure("models"))?;
    models
        .iter()
        .map(|value| {
            let row = value.as_object().ok_or_else(|| parse_failure("model"))?;
            let name = model_name(row.get("model")).ok_or_else(|| parse_failure("model name"))?;
            let cap = nonnegative(row.get("cap"), "cap")?;
            let used = nonnegative(row.get("tokensUsed"), "tokensUsed")?;
            let credit =
                optional_nonnegative(row.get("creditTokens"), "creditTokens")?.unwrap_or(0.0);
            let window_hours = optional_nonnegative(row.get("windowHours"), "windowHours")?
                .map(|value| format!("{value:.0}").parse::<u32>())
                .transpose()
                .map_err(|_| parse_failure("windowHours"))?;
            if window_hours.is_some_and(|hours| hours == 0 || hours > 8_760) {
                return Err(parse_failure("windowHours"));
            }
            let resets_at = row
                .get("periodEnd")
                .and_then(Value::as_str)
                .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
                .map(|date| date.with_timezone(&Utc))
                .or(fallback);
            Ok(ModelQuota {
                name,
                cap,
                used,
                credit,
                window_hours,
                resets_at,
            })
        })
        .filter_map(|result| match result {
            Ok(model) if model.cap > 0.0 && (model.window_hours.is_none() || premium) => {
                Some(Ok(model))
            }
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        })
        .collect()
}

/// Upstream `ctx.isDetailLabel`: non-empty, at most 120 characters, no control characters.
fn model_name(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| {
            !name.is_empty() && name.chars().count() <= 120 && !name.chars().any(char::is_control)
        })
        .map(str::to_string)
}

/// Upstream `ctx.date.iso`: an RFC 3339 timestamp, or a plain `YYYY-MM-DD`
/// date, which JavaScript reads as UTC midnight.
fn parse_credit_period_date(text: &str) -> Option<DateTime<Utc>> {
    if let Ok(date) = DateTime::parse_from_rfc3339(text) {
        return Some(date.with_timezone(&Utc));
    }
    if text.len() != 10 {
        return None;
    }
    let day = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
    Some(Utc.from_utc_datetime(&day.and_hms_opt(0, 0, 0)?))
}

/// `None` for a plan reported as disabled. A plan that is enabled must report
/// finite, non-negative totals and a positive allowance.
fn parse_credit_plan(value: &Value) -> Result<Option<CreditPlan>, ProviderError> {
    let object = value
        .as_object()
        .ok_or_else(|| parse_failure("expected object"))?;
    match object.get("enabled") {
        Some(Value::Bool(true)) => {}
        Some(Value::Bool(false)) => return Ok(None),
        _ => return Err(parse_failure("enabled")),
    }
    let allowance = credit_amount(object.get("allowanceCredits"), "allowanceCredits")?;
    let used = credit_amount(object.get("usedCredits"), "usedCredits")?;
    if allowance <= 0.0 {
        return Err(parse_failure("allowanceCredits"));
    }
    let date = |field: &str| match object.get(field) {
        Some(Value::String(text)) => parse_credit_period_date(text)
            .map(Some)
            .ok_or_else(|| parse_failure(field)),
        _ => Ok(None),
    };
    let models = match object.get("models") {
        Some(Value::Array(rows)) => rows
            .iter()
            .map(|value| {
                let row = value
                    .as_object()
                    .ok_or_else(|| parse_failure("credit model"))?;
                Ok(CreditModel {
                    name: model_name(row.get("model"))
                        .ok_or_else(|| parse_failure("credit model name"))?,
                    used: optional_credit_amount(row.get("creditsThisMonth"), "creditsThisMonth")?,
                    credits_per_million_tokens: optional_credit_amount(
                        row.get("approxCreditsPerMTokens"),
                        "approxCreditsPerMTokens",
                    )?,
                })
            })
            .collect::<Result<_, ProviderError>>()?,
        _ => Vec::new(),
    };
    Ok(Some(CreditPlan {
        allowance,
        used,
        period_start: date("periodStart")?,
        period_end: date("periodEnd")?,
        models,
        pack: optional_credit_amount(object.get("packCredits"), "packCredits")?,
        frozen: object.get("frozen") == Some(&Value::Bool(true)),
    }))
}

/// One Credits window over the billing period, with per-model detail rows and
/// no token windows or prepaid balance.
fn credit_plan_result(tenant: Tenant, plan: &CreditPlan) -> ProviderFetchResult {
    let window_minutes = match (plan.period_start, plan.period_end) {
        // Upstream rounds the millisecond span to whole minutes.
        (Some(start), Some(end)) if end > start => {
            u32::try_from(((end - start).num_milliseconds() + 30_000) / 60_000).ok()
        }
        _ => None,
    };
    let primary = RateWindow::with_details(
        (plan.used / plan.allowance * 100.0).clamp(0.0, 100.0),
        window_minutes,
        plan.period_end,
        Some(format!(
            "{} / {}",
            credit_text(Some(plan.used)),
            credit_text(Some(plan.allowance))
        )),
    )
    .with_description_as_detail()
    .with_quota(plan.allowance, "credits");
    let usage = UsageSnapshot::new(primary)
        .with_primary_label("Credits")
        .with_organization(tenant.name())
        .with_login_method("Dashboard session");

    let listed = &plan.models[..plan.models.len().min(MAX_CREDIT_MODEL_ROWS)];
    let mut rows: Vec<(&str, String, &str, String)> = Vec::new();
    for (index, model) in listed.iter().enumerate() {
        rows.push((
            "Credits used",
            format!("credits-used-{index}"),
            &model.name,
            credit_text(model.used),
        ));
    }
    if plan.models.len() > MAX_CREDIT_MODEL_ROWS {
        rows.push((
            "Credits used",
            "credits-used-other".into(),
            "Other models",
            NOT_REPORTED.into(),
        ));
    }
    for (index, model) in listed.iter().enumerate() {
        rows.push((
            "Credits per million tokens",
            format!("credits-weight-{index}"),
            &model.name,
            credit_text(model.credits_per_million_tokens),
        ));
    }
    if let Some(pack) = plan.pack {
        rows.push((
            "Credits",
            "credits-pack".into(),
            "Top-up credits",
            credit_text(Some(pack)),
        ));
    }
    if plan.frozen {
        rows.push((
            "Credits",
            "credits-frozen".into(),
            "Paused during grace period",
            NOT_REPORTED.into(),
        ));
    }
    let details = rows.into_iter().filter_map(|(section, id, title, value)| {
        ProviderDisplayDetail::new(id, title, value)?.with_section_title(section)
    });
    ProviderFetchResult::new(usage, "web").with_display_details(details)
}

/// Upstream `ctx.format.number(value, { maximumFractionDigits: 3 })`, or "—"
/// for a figure the plan did not report.
fn credit_text(value: Option<f64>) -> String {
    value.map_or_else(
        || NOT_REPORTED.to_string(),
        |value| format::number(value, 3),
    )
}

fn credit_amount(value: Option<&Value>, field: &str) -> Result<f64, ProviderError> {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or_else(|| parse_failure(field))
}

fn optional_credit_amount(
    value: Option<&Value>,
    field: &str,
) -> Result<Option<f64>, ProviderError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => credit_amount(Some(value), field).map(Some),
    }
}

fn model_window(model: &ModelQuota) -> RateWindow {
    let mut window = RateWindow::with_details(
        (model.used / model.cap * 100.0).clamp(0.0, 100.0),
        model.window_hours.map(|hours| hours * 60),
        model.resets_at,
        None,
    );
    window.reset_description = Some(format!(
        "{} · {:.0} / {:.0} tokens{}",
        model.name,
        model.used,
        model.cap,
        if model.credit > 0.0 {
            format!(" · {:.0} credit-funded", model.credit)
        } else {
            String::new()
        }
    ));
    window
}

fn nonnegative(value: Option<&Value>, field: &str) -> Result<f64, ProviderError> {
    value
        .and_then(safe_integer_number)
        .filter(|value| *value >= 0.0)
        .ok_or_else(|| parse_failure(field))
}
fn optional_nonnegative(value: Option<&Value>, field: &str) -> Result<Option<f64>, ProviderError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => nonnegative(Some(value), field).map(Some),
    }
}
fn safe_integer_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| {
        number.is_finite() && number.fract() == 0.0 && number.abs() <= MAX_SAFE_INTEGER
    })
}

fn credits_cost(credits: &Value) -> Option<CostSnapshot> {
    let balance_micros = safe_integer_number(credits.get("balanceMicros")?)?;
    let currency = match credits.get("currency") {
        None | Some(Value::Null) => "EUR".to_string(),
        Some(Value::String(currency)) => currency.to_ascii_uppercase(),
        Some(_) => return None,
    };
    if currency.len() != 3 || !currency.chars().all(|ch| ch.is_ascii_uppercase()) {
        return None;
    }
    Some(
        CostSnapshot::new(0.0, currency, "Prepaid balance")
            .with_balance(balance_micros.max(0.0) / 1_000_000.0),
    )
}

fn monthly_reset_fallback(period_start: &str) -> Option<DateTime<Utc>> {
    let bytes = period_start.as_bytes();
    if bytes.len() < 10
        || (bytes.len() > 10 && bytes[10] != b'T')
        || bytes[4] != b'-'
        || bytes[7] != b'-'
    {
        return None;
    }
    let year = parse_ascii_digits(&bytes[..4])?;
    let month = parse_ascii_digits(&bytes[5..7])?;
    let day = parse_ascii_digits(&bytes[8..10])?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (year, month) = if month == 12 {
        (year.checked_add(1)?, 1)
    } else {
        (year, month + 1)
    };
    Utc.with_ymd_and_hms(year, month as u32, 1, 0, 0, 0)
        .single()
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<i32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    bytes.iter().try_fold(0_i32, |value, digit| {
        value.checked_mul(10)?.checked_add(i32::from(*digit - b'0'))
    })
}

/// Return the tenant dashboard for a Helmcode account organization.
pub fn dashboard_url_for_organization(organization: Option<&str>) -> &'static str {
    if organization == Some("NaN Builders") {
        "https://cloud.nan.builders/dashboard"
    } else {
        "https://cloud.helmcode.com/dashboard"
    }
}
fn parse_failure(field: impl AsRef<str>) -> ProviderError {
    ProviderError::Parse(format!(
        "Helmcode quota response format changed: {}",
        field.as_ref()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::detection::BrowserType;
    use crate::browser::session_scan::test_support::FakeCookieStore;
    use crate::providers::test_support::{
        mock_response, mock_response_expect, mock_status, mock_status_expect,
    };
    use serde_json::json;

    const QUOTA_GOLDEN: &str = r#"{"periodStart":"2026-09-01","models":[
        {"model":"helm-monthly","cap":2000000000,"tokensUsed":73854494,"remaining":1926145506,"periodEnd":"2026-10-01T00:00:00Z","updatedAt":"2026-09-05T01:30:34Z"},
        {"model":"helm-rolling-a","cap":3000000000,"tokensUsed":0,"remaining":3000000000,"periodEnd":"2026-10-04T19:25:48Z","windowHours":4,"fullWindowTokens":400000000},
        {"model":"helm-rolling-b","cap":3000000000,"tokensUsed":0,"remaining":3000000000,"periodEnd":"2026-10-04T19:25:48Z","windowHours":4,"fullWindowTokens":400000000},
        {"model":"helm-monthly-b","cap":3000000000,"tokensUsed":0,"remaining":3000000000,"periodEnd":"2026-10-01T00:00:00Z"},
        {"model":"helm-monthly-c","cap":500000000,"tokensUsed":0,"remaining":500000000,"periodEnd":"2026-10-01T00:00:00Z"},
        {"model":"helm-monthly-d","cap":1000000000,"tokensUsed":0,"remaining":1000000000,"periodEnd":"2026-10-01T00:00:00Z"}
    ]}"#;
    const BILLING_FREE: &str = r#"{"subscription":{"status":"active","premium":false,"currency":"eur","currentPeriodStart":1788549948,"currentPeriodEnd":1791141948,"cancelAtPeriodEnd":false,"cancelAt":null,"id":"sub_redacted"},"paymentMethod":null,"address":{}}"#;
    const BILLING_PREMIUM: &str = r#"{"subscription":{"status":"active","premium":true,"currency":"eur","currentPeriodStart":1788549948,"currentPeriodEnd":1791141948,"cancelAtPeriodEnd":false,"cancelAt":null,"id":"sub_redacted"},"paymentMethod":null,"address":{}}"#;
    const CREDITS: &str = r#"{"balanceMicros":12500000,"currency":"eur"}"#;

    fn provider_at(api_base: &str) -> HelmcodeProvider {
        let mut provider = HelmcodeProvider::new();
        provider.api_base_override = Some(api_base.to_string());
        provider.client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("test client builds");
        provider
    }

    fn fetch_context(workspace_id: Option<&str>) -> FetchContext {
        FetchContext {
            source_mode: SourceMode::Web,
            manual_cookie_header: Some("session=test-cookie".to_string()),
            workspace_id: workspace_id.map(str::to_string),
            ..FetchContext::default()
        }
    }

    async fn mock_fetch(
        billing_status: usize,
        billing_body: &str,
        credits_status: usize,
        credits_body: &str,
        workspace_id: Option<&str>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let mut server = mockito::Server::new_async().await;
        let probe = mock_status_expect(&mut server, "GET", "/api/usage/credits", 404, 1).await;
        let quota = mock_response(&mut server, "GET", "/api/usage/quota", 200, QUOTA_GOLDEN).await;
        let billing = mock_response(
            &mut server,
            "GET",
            "/api/billing",
            billing_status,
            billing_body,
        )
        .await;
        let credits = mock_response_expect(
            &mut server,
            "GET",
            "/api/billing/credits",
            credits_status,
            credits_body,
            if workspace_id.is_some_and(|id| id.eq_ignore_ascii_case("nanBuilders")) {
                0
            } else {
                1
            },
        )
        .await;

        let result = provider_at(&server.url())
            .fetch_usage(&fetch_context(workspace_id))
            .await;
        probe.assert_async().await;
        quota.assert_async().await;
        billing.assert_async().await;
        credits.assert_async().await;
        result
    }

    fn browser_context() -> FetchContext {
        FetchContext {
            source_mode: SourceMode::Web,
            ..FetchContext::default()
        }
    }

    /// Mocks the Helmcode flow for one exact Cookie header (probe, quota, billing, credits).
    async fn mock_cookie_flow(
        server: &mut mockito::ServerGuard,
        cookie: &str,
    ) -> Vec<mockito::Mock> {
        vec![
            server
                .mock("GET", "/api/usage/credits")
                .match_header("cookie", cookie)
                .with_status(404)
                .expect(1)
                .create_async()
                .await,
            server
                .mock("GET", "/api/usage/quota")
                .match_header("cookie", cookie)
                .with_status(200)
                .with_body(QUOTA_GOLDEN)
                .expect(1)
                .create_async()
                .await,
            server
                .mock("GET", "/api/billing")
                .match_header("cookie", cookie)
                .with_status(200)
                .with_body(BILLING_FREE)
                .expect(1)
                .create_async()
                .await,
            server
                .mock("GET", "/api/billing/credits")
                .match_header("cookie", cookie)
                .with_status(200)
                .with_body(CREDITS)
                .expect(1)
                .create_async()
                .await,
        ]
    }

    #[tokio::test]
    async fn browser_cookies_reach_helmcode_only_when_the_request_scope_allows_them() {
        let store = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "helmcode.com",
            &[
                (".helmcode.com", "domain_session", "domain-value"),
                ("cloud-api.helmcode.com", "api_session", "api-value"),
                ("helmcode.com", "bare_session", "bare-value"),
                ("cloud.helmcode.com", "cloud_session", "cloud-value"),
            ],
        );
        let mut server = mockito::Server::new_async().await;
        // Exact header: the domain cookie and the host cookie are sent; the two
        // host-only cookies never are.
        let mocks = mock_cookie_flow(
            &mut server,
            "domain_session=domain-value; api_session=api-value",
        )
        .await;

        let result = provider_at(&server.url())
            .fetch_web_from(&browser_context(), &store)
            .await;

        assert!(result.is_ok());
        for mock in mocks {
            mock.assert_async().await;
        }
    }

    #[tokio::test]
    async fn host_only_browser_cookies_never_reach_helmcode() {
        let store = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "helmcode.com",
            &[
                ("helmcode.com", "bare_session", "bare-value"),
                ("cloud.helmcode.com", "cloud_session", "cloud-value"),
            ],
        );
        let mut server = mockito::Server::new_async().await;
        // No request may reach the mock: host-only cookies are not in scope.
        let probe = server
            .mock("GET", "/api/usage/credits")
            .expect(0)
            .create_async()
            .await;

        let result = provider_at(&server.url())
            .fetch_web_from(&browser_context(), &store)
            .await;

        assert!(matches!(result, Err(ProviderError::NotInstalled(_))));
        probe.assert_async().await;
    }

    #[tokio::test]
    async fn browser_cookies_reach_nan_builders_only_when_the_request_scope_allows_them() {
        let store = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "nan.builders",
            &[
                (".nan.builders", "domain_session", "domain-value"),
                ("cloud-api.nan.builders", "api_session", "api-value"),
                ("nan.builders", "bare_session", "bare-value"),
                ("cloud.nan.builders", "cloud_session", "cloud-value"),
            ],
        );
        let mut server = mockito::Server::new_async().await;
        let mocks = mock_cookie_flow(
            &mut server,
            "domain_session=domain-value; api_session=api-value",
        )
        .await;

        let result = provider_at(&server.url())
            .fetch_web_from(&browser_context(), &store)
            .await
            .unwrap();

        assert_eq!(
            result.usage.account_organization.as_deref(),
            Some("NaN Builders")
        );
        // NaN Builders makes no prepaid balance request, so the fourth mock stays unused.
        for mock in &mocks[..3] {
            mock.assert_async().await;
        }
    }

    #[test]
    fn dashboard_url_uses_the_account_tenant() {
        assert_eq!(
            dashboard_url_for_organization(Some("NaN Builders")),
            "https://cloud.nan.builders/dashboard"
        );
        assert_eq!(
            dashboard_url_for_organization(None),
            "https://cloud.helmcode.com/dashboard"
        );
        assert_eq!(
            dashboard_url_for_organization(Some("Other")),
            "https://cloud.helmcode.com/dashboard"
        );
    }

    #[test]
    fn parses_cloud_golden_as_free_quota_with_prepaid_balance() {
        let quota: Value = serde_json::from_str(QUOTA_GOLDEN).unwrap();
        let models = parse_models(&quota, false).unwrap();
        let mut models = models;
        models.sort_by(|a, b| {
            (b.used / b.cap)
                .partial_cmp(&(a.used / a.cap))
                .unwrap()
                .then_with(|| a.name.cmp(&b.name))
        });
        let usage =
            UsageSnapshot::new(model_window(&models[0])).with_organization("Helmcode Cloud");
        let primary = &usage.primary;
        assert!((primary.used_percent - 73_854_494.0 / 2_000_000_000.0 * 100.0).abs() < 1e-10);
        assert_eq!(
            primary.resets_at,
            Some(
                DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
                    .unwrap()
                    .into()
            )
        );
        assert_eq!(
            usage.account_organization.as_deref(),
            Some("Helmcode Cloud")
        );
        assert_eq!(
            models
                .iter()
                .skip(1)
                .map(|m| m.name.as_str())
                .collect::<Vec<_>>(),
            ["helm-monthly-b", "helm-monthly-c", "helm-monthly-d"]
        );
        let cost = credits_cost(&serde_json::from_str(CREDITS).unwrap()).unwrap();
        assert_eq!(cost.balance, Some(12.5));
        assert_eq!(cost.currency_code, "EUR");
        assert_eq!(cost.period, "Prepaid balance");
    }

    #[tokio::test]
    async fn premium_billing_reveals_rolling_windows_and_requires_boolean_true() {
        let quota: Value = serde_json::from_str(QUOTA_GOLDEN).unwrap();
        let premium = parse_models(&quota, true).unwrap();
        assert_eq!(premium.len(), 6);
        let rolling = premium
            .iter()
            .find(|model| model.name == "helm-rolling-a")
            .unwrap();
        assert_eq!(rolling.window_hours, Some(4));
        assert_eq!(rolling.window_hours.map(|hours| hours * 60), Some(240));
        assert_eq!(
            rolling.resets_at,
            Some(
                DateTime::parse_from_rfc3339("2026-10-04T19:25:48Z")
                    .unwrap()
                    .into()
            )
        );
        assert_eq!(premium[0].window_hours, None);

        for billing in [
            "{}",
            r#"{"subscription":{"premium":"true"}}"#,
            r#"{"subscription":{"premium":1}}"#,
            r#"{"subscription":{"premium":null}}"#,
        ] {
            let result = mock_fetch(200, billing, 200, CREDITS, None)
                .await
                .unwrap_or_else(|error| panic!("billing {billing} failed quota fetch: {error}"));
            assert_eq!(result.usage.extra_rate_windows.len(), 3, "{billing}");
            assert_eq!(result.usage.primary.window_minutes, None, "{billing}");
            for window in &result.usage.extra_rate_windows {
                assert_eq!(window.window.window_minutes, None, "{billing}");
            }
        }
    }

    #[test]
    fn monthly_fallback_is_first_day_of_the_next_month_and_clamps_usage() {
        let quota = json!({"periodStart":"2026-12-15","models":[
            {"model":"helm-unlimited","cap":0,"tokensUsed":100},
            {"model":"helm-a","cap":1000,"tokensUsed":2000,"creditTokens":20}
        ]});
        let models = parse_models(&quota, false).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "helm-a");
        assert_eq!(model_window(&models[0]).used_percent, 100.0);
        assert_eq!(
            models[0].resets_at,
            Some(
                DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z")
                    .unwrap()
                    .into()
            )
        );
        assert!(
            model_window(&models[0])
                .reset_description
                .unwrap()
                .contains("20 credit-funded")
        );

        assert_eq!(
            monthly_reset_fallback("2026-09-15T08:00:00Z"),
            Some(
                DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
                    .unwrap()
                    .into()
            )
        );

        let malformed_end = json!({"periodStart":"2026-09-01","models":[
            {"model":"helm-a","cap":1000,"tokensUsed":2000,"periodEnd":"not a date"}
        ]});
        assert_eq!(
            parse_models(&malformed_end, false).unwrap()[0].resets_at,
            Some(
                DateTime::parse_from_rfc3339("2026-10-01T00:00:00Z")
                    .unwrap()
                    .into()
            )
        );
    }

    #[test]
    fn period_start_fallback_matches_upstream_date_prefix_rules() {
        for invalid in [
            "2026-13-01",
            "2026-00-01",
            "2026-09-00",
            "2026-09-32",
            "garbage",
            "2026-09-01x",
        ] {
            assert_eq!(monthly_reset_fallback(invalid), None, "{invalid}");
        }
        assert!(monthly_reset_fallback("2026-02-31").is_some());
    }

    #[test]
    fn malformed_quota_schema_and_unsafe_integer_values_are_rejected() {
        let drifted = json!({"periodStart":"2026-09-01T00:00:00Z","models":[{"model":"helm-model-a","limit":1000000,"consumed":250000}]});
        assert!(matches!(
            parse_models(&drifted, false),
            Err(ProviderError::Parse(_))
        ));
        for cap in [json!(1.5), json!(-1), json!(9_007_199_254_740_992_u64)] {
            let quota = json!({"periodStart":"2026-09-01","models":[{"model":"x","cap":cap,"tokensUsed":0}]});
            assert!(parse_models(&quota, true).is_err());
        }
        let too_many_hours = json!({"periodStart":"2026-09-01","models":[{"model":"x","cap":1,"tokensUsed":0,"windowHours":8761}]});
        assert!(parse_models(&too_many_hours, true).is_err());
    }

    #[test]
    fn credits_require_safe_integer_balance_and_valid_currency() {
        let cost = credits_cost(&json!({"balanceMicros":-1,"currency":"eur"})).unwrap();
        assert_eq!(cost.balance, Some(0.0));
        assert_eq!(cost.currency_code, "EUR");
        assert_eq!(
            credits_cost(&json!({"balanceMicros":12_500_000}))
                .unwrap()
                .currency_code,
            "EUR"
        );
        for malformed in [
            json!({"balanceMicros":12_500_000,"currency":12}),
            json!({"balanceMicros":"12500000"}),
            json!({"balanceMicros":12_500_000.5,"currency":"EUR"}),
            json!({"balanceMicros":9_007_199_254_740_992_u64,"currency":"EUR"}),
            json!({"balanceMicros":12_500_000,"currency":"EURO"}),
        ] {
            assert!(credits_cost(&malformed).is_none());
        }
    }

    #[tokio::test]
    async fn cloud_http_fetch_preserves_quota_and_enriches_premium_cost() {
        let result = mock_fetch(200, BILLING_FREE, 200, CREDITS, None)
            .await
            .unwrap();
        assert!(
            (result.usage.primary.used_percent - 73_854_494.0 / 2_000_000_000.0 * 100.0).abs()
                < 1e-10
        );
        assert_eq!(result.usage.primary.window_minutes, None);
        assert_eq!(result.usage.extra_rate_windows.len(), 3);
        assert_eq!(
            result.usage.account_organization.as_deref(),
            Some("Helmcode Cloud")
        );
        assert_eq!(
            result.cost.as_ref().and_then(|cost| cost.balance),
            Some(12.5)
        );
    }

    #[tokio::test]
    async fn nan_tenant_uses_its_identity_and_skips_prepaid_balance_request() {
        let result = mock_fetch(200, BILLING_FREE, 200, CREDITS, Some("nanBuilders"))
            .await
            .unwrap();
        assert_eq!(
            result.usage.account_organization.as_deref(),
            Some("NaN Builders")
        );
        assert!(result.cost.is_none());
        assert_eq!(
            dashboard_url_for_organization(result.usage.account_organization.as_deref()),
            "https://cloud.nan.builders/dashboard"
        );
    }

    #[tokio::test]
    async fn premium_http_billing_exposes_rolling_windows() {
        let result = mock_fetch(200, BILLING_PREMIUM, 200, CREDITS, None)
            .await
            .unwrap();
        assert_eq!(result.usage.extra_rate_windows.len(), 5);
        let rolling = result
            .usage
            .extra_rate_windows
            .iter()
            .find(|window| window.title == "helm-rolling-a")
            .unwrap();
        assert_eq!(rolling.window.window_minutes, Some(240));
        assert_eq!(result.usage.primary.window_minutes, None);
    }

    #[tokio::test]
    async fn monthly_fallback_http_snapshot_drops_zero_cap_and_has_no_extra_windows() {
        let quota_body = r#"{"periodStart":"2026-12-15","models":[
            {"model":"helm-unlimited","cap":0,"tokensUsed":100},
            {"model":"helm-a","cap":1000,"tokensUsed":2000,"creditTokens":20}
        ]}"#;
        let mut server = mockito::Server::new_async().await;
        let probe = mock_status_expect(&mut server, "GET", "/api/usage/credits", 404, 1).await;
        let quota = mock_response(&mut server, "GET", "/api/usage/quota", 200, quota_body).await;
        let billing = mock_response(&mut server, "GET", "/api/billing", 200, "{}").await;
        let credits = mock_response(&mut server, "GET", "/api/billing/credits", 200, "{}").await;
        let result = provider_at(&server.url())
            .fetch_tenant(Tenant::Helmcode, "session=test-cookie")
            .await
            .unwrap();
        assert_eq!(result.usage.primary.used_percent, 100.0);
        assert_eq!(
            result.usage.primary.resets_at,
            Some(
                DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z")
                    .unwrap()
                    .into()
            )
        );
        assert!(
            result
                .usage
                .primary
                .reset_description
                .as_deref()
                .unwrap()
                .contains("20 credit-funded")
        );
        assert!(result.usage.extra_rate_windows.is_empty());
        probe.assert_async().await;
        quota.assert_async().await;
        billing.assert_async().await;
        credits.assert_async().await;
    }

    #[tokio::test]
    async fn optional_http_failures_never_discard_quota_or_become_auth_errors() {
        for status in [401, 403, 302, 429, 503] {
            let billing_failed = mock_fetch(status, "{}", 200, CREDITS, None)
                .await
                .unwrap_or_else(|error| {
                    panic!("billing HTTP {status} failed quota fetch: {error}")
                });
            assert_eq!(billing_failed.usage.extra_rate_windows.len(), 3);
            assert!(billing_failed.cost.is_some());

            let credits_failed = mock_fetch(200, BILLING_FREE, status, "{}", None)
                .await
                .unwrap_or_else(|error| {
                    panic!("credits HTTP {status} failed quota fetch: {error}")
                });
            assert_eq!(credits_failed.usage.extra_rate_windows.len(), 3);
            assert!(credits_failed.cost.is_none());
        }

        let unavailable = mock_fetch(503, "bad JSON", 503, "bad JSON", None)
            .await
            .expect("503 optional endpoints leave quota available");
        assert_eq!(unavailable.usage.extra_rate_windows.len(), 3);
        assert!(unavailable.cost.is_none());
    }

    #[tokio::test]
    async fn malformed_or_oversized_optional_bodies_are_absent() {
        let oversized = " ".repeat(MAX_RESPONSE_BYTES + 1);
        for body in ["not json", "[]", oversized.as_str()] {
            let result = mock_fetch(200, body, 200, CREDITS, None).await.unwrap();
            assert_eq!(result.usage.extra_rate_windows.len(), 3);
            assert_eq!(
                result.cost.as_ref().and_then(|cost| cost.balance),
                Some(12.5)
            );
        }
        let result = mock_fetch(200, BILLING_FREE, 200, "not json", None)
            .await
            .unwrap();
        assert_eq!(result.usage.extra_rate_windows.len(), 3);
        assert!(result.cost.is_none());

        let malformed_credits = mock_fetch(
            200,
            BILLING_FREE,
            200,
            r#"{"balanceMicros":12500000,"currency":12}"#,
            None,
        )
        .await
        .unwrap();
        assert_eq!(malformed_credits.usage.extra_rate_windows.len(), 3);
        assert!(malformed_credits.cost.is_none());
    }

    #[tokio::test]
    async fn quota_auth_responses_still_require_authentication() {
        for status in [401, 403, 302] {
            let mut server = mockito::Server::new_async().await;
            let probe = mock_status_expect(&mut server, "GET", "/api/usage/credits", 404, 1).await;
            let quota = mock_status(&mut server, "GET", "/api/usage/quota", status).await;
            let billing =
                mock_response(&mut server, "GET", "/api/billing", 200, BILLING_FREE).await;
            let result = provider_at(&server.url())
                .fetch_usage(&fetch_context(None))
                .await;
            assert!(
                matches!(result, Err(ProviderError::AuthRequired)),
                "HTTP {status}"
            );
            probe.assert_async().await;
            quota.assert_async().await;
            billing.assert_async().await;
        }
    }

    #[tokio::test]
    async fn quota_schema_drift_remains_a_parse_error_when_optional_billing_fails() {
        let mut server = mockito::Server::new_async().await;
        let probe = mock_status_expect(&mut server, "GET", "/api/usage/credits", 404, 1).await;
        let quota = mock_response(&mut server, "GET", "/api/usage/quota", 200, r#"{"periodStart":"2026-09-01T00:00:00Z","models":[{"model":"helm-model-a","limit":1000000,"consumed":250000}]}"#).await;
        let billing = mock_response(&mut server, "GET", "/api/billing", 503, "bad JSON").await;
        let result = provider_at(&server.url())
            .fetch_usage(&fetch_context(None))
            .await;
        assert!(matches!(result, Err(ProviderError::Parse(_))));
        probe.assert_async().await;
        quota.assert_async().await;
        billing.assert_async().await;
    }

    /// Upstream fixture `Tests/.../Helmcode/credits-usage.json` (upstream #5044).
    const USAGE_CREDITS: &str = r#"{
        "enabled": true,
        "tier": "inference",
        "periodStart": "2026-11-06T16:01:55Z",
        "periodEnd": "2026-12-06T16:01:55Z",
        "allowanceCredits": 7000,
        "usedCredits": 10.6,
        "remainingCredits": 6989.4,
        "packCredits": 25,
        "packExpiresAt": "2027-05-06T16:01:55Z",
        "frontierPaused": false,
        "frozen": false,
        "models": [
            {"model": "helm-credit-a", "displayName": "Helm Credit A", "description": "Fast general model",
             "approxCreditsPerMTokens": 1.075, "rates": {"inputPerM": 10.5, "cachedInputPerM": 0.21, "outputPerM": 42},
             "creditsThisMonth": 10.6, "tokensThisMonth": 4628477, "tags": ["ZDR"]},
            {"model": "helm-credit-b", "displayName": "Helm Credit B", "description": "Larger reasoning model",
             "approxCreditsPerMTokens": 11.45, "rates": {"inputPerM": 49, "cachedInputPerM": 1.05, "outputPerM": 154},
             "creditsThisMonth": 0, "tokensThisMonth": 0, "tags": ["ZDR"]}
        ]
    }"#;

    /// Serves the credit plan probe plus the legacy token-quota endpoints, and
    /// asserts the probe ran once and each legacy endpoint ran `legacy_hits` times.
    async fn credit_fetch(
        credits_status: usize,
        credits_body: &str,
        workspace_id: Option<&str>,
        legacy_hits: usize,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let mut server = mockito::Server::new_async().await;
        let probe = mock_response_expect(
            &mut server,
            "GET",
            "/api/usage/credits",
            credits_status,
            credits_body,
            1,
        )
        .await;
        let quota = mock_response_expect(
            &mut server,
            "GET",
            "/api/usage/quota",
            200,
            QUOTA_GOLDEN,
            legacy_hits,
        )
        .await;
        let billing = mock_response_expect(
            &mut server,
            "GET",
            "/api/billing",
            200,
            BILLING_FREE,
            legacy_hits,
        )
        .await;
        let result = provider_at(&server.url())
            .fetch_usage(&fetch_context(workspace_id))
            .await;
        probe.assert_async().await;
        quota.assert_async().await;
        billing.assert_async().await;
        result
    }

    fn detail<'a>(result: &'a ProviderFetchResult, section: &str, title: &str) -> Option<&'a str> {
        result
            .display_details()
            .iter()
            .find(|row| row.section_title() == Some(section) && row.title() == title)
            .map(|row| row.value())
    }

    #[tokio::test]
    async fn nan_credit_plan_replaces_frozen_token_quotas() {
        let result = credit_fetch(200, USAGE_CREDITS, Some("nanBuilders"), 0)
            .await
            .unwrap();
        let usage = &result.usage;
        assert_eq!(usage.primary_label.as_deref(), Some("Credits"));
        assert!((usage.primary.used_percent - 10.6 / 7000.0 * 100.0).abs() < 1e-10);
        assert_eq!(usage.primary.quota_limit, Some(7000.0));
        assert_eq!(usage.primary.quota_unit.as_deref(), Some("credits"));
        assert_eq!(
            usage.primary.reset_description.as_deref(),
            Some("10.6 / 7,000")
        );
        assert!(usage.primary.description_is_detail);
        assert_eq!(usage.primary.window_minutes, Some(43_200));
        assert_eq!(
            usage.primary.resets_at,
            Some(
                DateTime::parse_from_rfc3339("2026-12-06T16:01:55Z")
                    .unwrap()
                    .into()
            )
        );
        assert!(usage.extra_rate_windows.is_empty());
        assert!(result.cost.is_none());
        assert_eq!(usage.account_organization.as_deref(), Some("NaN Builders"));
        assert_eq!(usage.login_method.as_deref(), Some("Dashboard session"));
    }

    #[tokio::test]
    async fn date_only_credit_period_dates_are_utc_midnight() {
        // Upstream `ctx.date.iso` parses a date-only value as UTC midnight.
        let body = USAGE_CREDITS
            .replace(
                r#""periodStart": "2026-11-06T16:01:55Z""#,
                r#""periodStart": "2026-11-06""#,
            )
            .replace(
                r#""periodEnd": "2026-12-06T16:01:55Z""#,
                r#""periodEnd": "2026-12-06""#,
            );
        let result = credit_fetch(200, &body, Some("nanBuilders"), 0)
            .await
            .unwrap();
        let primary = &result.usage.primary;
        assert_eq!(primary.window_minutes, Some(43_200));
        assert_eq!(
            primary.resets_at,
            Some(
                DateTime::parse_from_rfc3339("2026-12-06T00:00:00Z")
                    .unwrap()
                    .into()
            )
        );
        assert_eq!(primary.quota_unit.as_deref(), Some("credits"));

        for garbage in ["not a date", "2026-13-01", ""] {
            for (original, field) in [
                (r#""periodStart": "2026-11-06""#, "periodStart"),
                (r#""periodEnd": "2026-12-06""#, "periodEnd"),
            ] {
                let body = body.replace(original, &format!(r#""{field}": "{garbage}""#));
                let result = credit_fetch(200, &body, Some("nanBuilders"), 0).await;
                assert!(
                    matches!(result, Err(ProviderError::Parse(_))),
                    "{field}={garbage:?}: {result:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn credit_details_carry_per_model_usage_weights_and_pack() {
        let result = credit_fetch(200, USAGE_CREDITS, Some("nanBuilders"), 0)
            .await
            .unwrap();
        assert_eq!(
            detail(&result, "Credits used", "helm-credit-a"),
            Some("10.6")
        );
        assert_eq!(detail(&result, "Credits used", "helm-credit-b"), Some("0"));
        assert_eq!(
            detail(&result, "Credits per million tokens", "helm-credit-a"),
            Some("1.075")
        );
        assert_eq!(
            detail(&result, "Credits per million tokens", "helm-credit-b"),
            Some("11.45")
        );
        assert_eq!(detail(&result, "Credits", "Top-up credits"), Some("25"));
        assert_eq!(
            detail(&result, "Credits", "Paused during grace period"),
            None
        );

        // A missing per-model figure is shown as unknown, never as zero.
        let missing = USAGE_CREDITS.replace(r#""creditsThisMonth": 10.6,"#, "");
        let result = credit_fetch(200, &missing, Some("nanBuilders"), 0)
            .await
            .unwrap();
        assert_eq!(detail(&result, "Credits used", "helm-credit-a"), Some("—"));

        // Twenty models are listed; the rest collapse into one row. A frozen
        // plan says so.
        let models = (0..21)
            .map(|index| json!({"model": format!("helm-{index:02}"), "creditsThisMonth": index, "approxCreditsPerMTokens": 1}))
            .collect::<Vec<_>>();
        let body = json!({"enabled": true, "allowanceCredits": 7000, "usedCredits": 1, "frozen": true, "models": models});
        let result = credit_fetch(200, &body.to_string(), Some("nanBuilders"), 0)
            .await
            .unwrap();
        assert_eq!(detail(&result, "Credits used", "helm-19"), Some("19"));
        assert_eq!(detail(&result, "Credits used", "helm-20"), None);
        assert_eq!(detail(&result, "Credits used", "Other models"), Some("—"));
        assert_eq!(
            detail(&result, "Credits per million tokens", "helm-20"),
            None
        );
        assert_eq!(
            detail(&result, "Credits", "Paused during grace period"),
            Some("—")
        );
        assert_eq!(detail(&result, "Credits", "Top-up credits"), None);
    }

    #[tokio::test]
    async fn tenants_without_a_credit_plan_keep_token_quotas() {
        for workspace in [None, Some("nanBuilders")] {
            for (status, body) in [(404, "{}"), (200, r#"{"enabled":false}"#)] {
                let result = credit_fetch(status, body, workspace, 1)
                    .await
                    .unwrap_or_else(|error| panic!("{workspace:?} {status} {body}: {error}"));
                assert_eq!(result.usage.primary_label, None);
                assert_eq!(result.usage.primary.quota_unit, None);
                assert_eq!(result.usage.extra_rate_windows.len(), 3);
                assert!(result.display_details().is_empty());
            }
        }
    }

    #[tokio::test]
    async fn reported_zero_credits_stay_zero_without_inventing_a_billing_period() {
        let result = credit_fetch(
            200,
            r#"{"enabled":true,"allowanceCredits":7000,"usedCredits":0}"#,
            Some("nanBuilders"),
            0,
        )
        .await
        .unwrap();
        assert_eq!(result.usage.primary.used_percent, 0.0);
        assert_eq!(result.usage.primary.resets_at, None);
        assert_eq!(result.usage.primary.window_minutes, None);
        assert_eq!(result.usage.primary_label.as_deref(), Some("Credits"));
    }

    #[tokio::test]
    async fn malformed_credit_totals_fail_instead_of_reporting_an_empty_plan() {
        for body in [
            r#"{"enabled":true,"allowanceCredits":"7000","usedCredits":1}"#,
            r#"{"enabled":true,"allowanceCredits":0,"usedCredits":1}"#,
            r#"{"enabled":true,"allowanceCredits":7000,"usedCredits":-1}"#,
            r#"{"enabled":true,"allowanceCredits":7000}"#,
            r#"{"enabled":true,"allowanceCredits":7000,"usedCredits":1e400}"#,
            r#"{"enabled":true,"allowanceCredits":true,"usedCredits":1}"#,
            r#"{"enabled":true,"allowanceCredits":7000,"usedCredits":1,"models":[{"model":"a","creditsThisMonth":-1}]}"#,
            r#"{"enabled":true,"allowanceCredits":7000,"usedCredits":1,"models":["a"]}"#,
            r#"{"enabled":true,"allowanceCredits":7000,"usedCredits":1,"packCredits":"25"}"#,
            "{}",
            r#"{"enabled":null}"#,
            r#"{"enabled":"true"}"#,
            "[]",
            "not JSON",
        ] {
            let result = credit_fetch(200, body, Some("nanBuilders"), 0).await;
            assert!(
                matches!(result, Err(ProviderError::Parse(_))),
                "{body}: {result:?}"
            );
        }
    }

    #[tokio::test]
    async fn failing_credit_probe_fails_instead_of_returning_frozen_token_quotas() {
        for status in [429, 500, 403, 400] {
            let result = credit_fetch(status, "{}", Some("nanBuilders"), 0).await;
            match (status, &result) {
                (429, Err(ProviderError::Other(message))) => {
                    assert!(message.contains("rate limit"), "{message}");
                }
                (500, Err(ProviderError::Other(message))) => {
                    assert!(message.contains("unavailable"), "{message}");
                }
                (403, Err(ProviderError::AuthRequired)) => {}
                (400, Err(ProviderError::Other(message))) => {
                    assert!(message.contains("HTTP 400"), "{message}");
                }
                _ => panic!("HTTP {status}: {result:?}"),
            }
        }
    }
}
