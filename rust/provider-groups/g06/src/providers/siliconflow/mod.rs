//! SiliconFlow prepaid balance in CNY (China host) or USD (international host).
//!
//! Ported from upstream CodexBar (`Resources/Plugins/siliconflow.ts`,
//! `Providers/SiliconFlow/SiliconFlowSettingsReader.swift`, upstream #4925).
//! One non-billable `GET {origin}/v1/user/info` per refresh with the API key as
//! a bearer token. Response bodies are never echoed in errors and the key is
//! never logged.

#[cfg(test)]
mod tests;

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, StatusCode, header::ACCEPT};
use serde_json::{Map, Value};

use crate::core::{
    ApiRegionOption, FetchContext, Provider, ProviderDisplayDetail, ProviderError,
    ProviderFetchResult, ProviderId, ProviderStateKind, RateWindow, SourceMode, UsageSnapshot,
};
use crate::locale::LocaleKey;
use crate::providers::{BoundedBodyError, format, read_bounded_response, resolve_api_key};

const ORIGIN_CN: &str = "https://api.siliconflow.cn";
const ORIGIN_GLOBAL: &str = "https://api.siliconflow.com";
#[doc(hidden)]
pub const BALANCE_PATH: &str = "/v1/user/info";
const API_KEY_ENV: &str = "SILICONFLOW_API_KEY";
const BASE_URL_ENV: &str = "SILICONFLOW_BASE_URL";
const CREDENTIAL_TARGET: &str = "codexbar-siliconflow";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const LOGIN_METHOD: &str = "API key";
const SECTION: &str = "Balance";
const NORMAL_STATUS: &str = "normal";
const DASHBOARD_CN: &str = "https://cloud.siliconflow.cn";
const DASHBOARD_GLOBAL: &str = "https://cloud.siliconflow.com";

const SUCCESS_CODE: i64 = 20000;
const EXPIRED_KEY_CODE: i64 = 30014;
const RETIRED_CODE: i64 = 20092;

const CHECK_KEY: &str = "Check your API key in Settings.";
const RETIRED: &str =
    "SiliconFlow refused the balance query. Check the balance in the SiliconFlow console.";
const RATE_LIMITED: &str = "SiliconFlow is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "SiliconFlow request failed. Try refreshing later.";
const UNRECOGNIZED: &str =
    "SiliconFlow returned an unrecognized response. Update CodexBar and try again.";
const ORIGIN_INVALID: &str =
    "SiliconFlow API origin must be https://api.siliconflow.cn or https://api.siliconflow.com.";

/// The two SiliconFlow planes. The host decides the currency: CNY on .cn, USD on .com.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    China,
    Global,
}

impl Region {
    fn origin(self) -> &'static str {
        match self {
            Region::China => ORIGIN_CN,
            Region::Global => ORIGIN_GLOBAL,
        }
    }

    /// Value the region picker stores for this region.
    fn setting_value(self) -> &'static str {
        match self {
            Region::China => "cn",
            Region::Global => "global",
        }
    }

    /// Stored region setting. Unset or unknown values use China, the upstream default.
    fn from_setting(raw: Option<&str>) -> Region {
        match raw
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("global" | "intl" | "international") => Region::Global,
            _ => Region::China,
        }
    }

    /// en_US style amount with the sign before the symbol, as the other providers print it.
    fn money(self, value: f64) -> String {
        let text = format::usd(value);
        match self {
            Region::Global => text,
            Region::China => text.replacen('$', "CN¥", 1),
        }
    }
}

/// Settings region picker: China first, the default when nothing is saved.
const REGIONS: &[ApiRegionOption] = &[
    ApiRegionOption {
        value: "cn",
        label_key: LocaleKey::RegionSiliconFlowChina,
        literal_label: None,
    },
    ApiRegionOption {
        value: "global",
        label_key: LocaleKey::RegionSiliconFlowGlobal,
        literal_label: None,
    },
];

/// Console link for the stored region: the international console for the global plane.
pub fn dashboard_url_for_region(value: Option<&str>) -> &'static str {
    match Region::from_setting(value) {
        Region::China => DASHBOARD_CN,
        Region::Global => DASHBOARD_GLOBAL,
    }
}

/// Upstream `normalizedOrigin`: https only, one of the two hosts, no port,
/// userinfo, query or fragment, and a path that is empty or `v1` once every
/// surrounding `/` is trimmed. A scheme-less value is read as https.
fn parse_origin(raw: &str) -> Option<Region> {
    let raw = raw.trim();
    let rest = if raw
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        &raw[8..]
    } else if raw.contains("://") {
        return None;
    } else {
        raw
    };
    let (host, path) = match rest.find('/') {
        Some(index) => rest.split_at(index),
        None => (rest, ""),
    };
    if !matches!(path.trim_matches('/'), "" | "v1") {
        return None;
    }
    match host.to_ascii_lowercase().as_str() {
        "api.siliconflow.cn" => Some(Region::China),
        "api.siliconflow.com" => Some(Region::Global),
        _ => None,
    }
}

/// A region saved in Settings wins, as upstream does. Otherwise
/// `SILICONFLOW_BASE_URL` is used when set, and must then be valid. With neither,
/// the China host.
fn resolve_origin(
    env_origin: Option<&str>,
    setting: Option<&str>,
) -> Result<Region, ProviderError> {
    if setting.is_some_and(|value| !value.trim().is_empty()) {
        return Ok(Region::from_setting(setting));
    }
    match env_origin.map(str::trim).filter(|value| !value.is_empty()) {
        Some(raw) => parse_origin(raw).ok_or_else(|| ProviderError::Other(ORIGIN_INVALID.into())),
        None => Ok(Region::China),
    }
}

/// Stored region setting a valid `SILICONFLOW_BASE_URL` names; `None` when unset or invalid.
/// Takes the variable's value so tests can pass it in.
pub fn env_region_setting(env_origin: Option<&str>) -> Option<&'static str> {
    env_origin.and_then(parse_origin).map(Region::setting_value)
}

/// Console link for an unsaved or saved region. An empty region follows the
/// environment origin, else China.
pub fn dashboard_url_with_env(region: &str, env_origin: Option<&str>) -> &'static str {
    let value = if region.trim().is_empty() {
        env_region_setting(env_origin)
    } else {
        Some(region)
    };
    dashboard_url_for_region(value)
}

pub struct SiliconFlowProvider {
    client: Client,
    /// Test-only override of the origin. Production always leaves it unset.
    base_url: Option<String>,
}

impl SiliconFlowProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(REQUEST_TIMEOUT)
                .build()
                .unwrap_or_else(|_| Client::new()),
            base_url: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn with_base_url(base_url: &str) -> Self {
        Self {
            base_url: Some(base_url.trim_end_matches('/').to_owned()),
            ..Self::new()
        }
    }

    async fn fetch_api(
        &self,
        ctx: &FetchContext,
        env_origin: Option<&str>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let setting = ctx.api_region.as_deref();
        let (base, region) = match &self.base_url {
            Some(base) => (base.clone(), Region::from_setting(setting)),
            None => {
                let region = resolve_origin(env_origin, setting)?;
                (region.origin().to_owned(), region)
            }
        };
        let key = resolve_api_key(ctx.api_key.as_deref(), CREDENTIAL_TARGET, &[API_KEY_ENV])
            .map_err(|_| ProviderError::NotInstalled(CHECK_KEY.into()))?;
        let response = self
            .client
            .get(format!("{base}{BALANCE_PATH}"))
            .bearer_auth(key.trim())
            .header(ACCEPT, "application/json")
            .send()
            .await?;
        let status = response.status();
        if status != StatusCode::OK {
            return Err(status_error(status));
        }
        let body = read_bounded_response(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(|error| match error {
                BoundedBodyError::Read(error) => ProviderError::Network(error),
                BoundedBodyError::TooLarge => unrecognized(),
            })?;
        let balance = parse_balance(&body)?;
        Ok(build_result(&balance, region))
    }
}

impl Default for SiliconFlowProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for SiliconFlowProvider {
    fn id(&self) -> ProviderId {
        ProviderId::SiliconFlow
    }

    fn api_region_options(&self) -> &'static [ApiRegionOption] {
        REGIONS
    }

    fn error_state_kind(&self, error: &ProviderError) -> ProviderStateKind {
        match error {
            // A rejected key (401, 403 or code 30014) needs a new key, as an expired session does.
            ProviderError::Other(message) if message == CHECK_KEY => {
                ProviderStateKind::ExpiredSession
            }
            _ => error.state_kind(),
        }
    }

    fn default_api_region(&self) -> Option<&'static str> {
        env_region_setting(std::env::var(BASE_URL_ENV).ok().as_deref())
    }

    fn dashboard_url_for_region(&self, region: &str) -> Option<String> {
        // Nothing saved: the dashboard follows a valid environment origin, else China.
        let env_origin = std::env::var(BASE_URL_ENV).ok();
        Some(dashboard_url_with_env(region, env_origin.as_deref()).to_string())
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::OAuth => {
                let env_origin = std::env::var(BASE_URL_ENV).ok();
                self.fetch_api(ctx, env_origin.as_deref()).await
            }
            SourceMode::Web | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }
}

/// Non-200 statuses decide the error from the status alone; the body is not read.
fn status_error(status: StatusCode) -> ProviderError {
    ProviderError::Other(
        match status.as_u16() {
            410 => RETIRED,
            401 | 403 => CHECK_KEY,
            429 => RATE_LIMITED,
            _ => REQUEST_FAILED,
        }
        .into(),
    )
}

fn unrecognized() -> ProviderError {
    ProviderError::Parse(UNRECOGNIZED.into())
}

#[derive(Debug, Clone, PartialEq)]
struct Balance {
    total: f64,
    purchased: Option<f64>,
    bonus: Option<f64>,
    status: Option<String>,
}

/// `{"code":20000,"status":true,"data":{"totalBalance":…}}`. Amounts are JSON
/// numbers or plain decimal strings (no exponent). Anything else fails closed.
fn parse_balance(body: &[u8]) -> Result<Balance, ProviderError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| unrecognized())?;
    let root = value.as_object().ok_or_else(unrecognized)?;
    let code = root
        .get("code")
        .and_then(code_value)
        .ok_or_else(unrecognized)?;
    match code {
        SUCCESS_CODE => {}
        RETIRED_CODE => return Err(ProviderError::Other(RETIRED.into())),
        EXPIRED_KEY_CODE => return Err(ProviderError::Other(CHECK_KEY.into())),
        _ => return Err(unrecognized()),
    }
    if root.get("status") != Some(&Value::Bool(true)) {
        return Err(unrecognized());
    }
    let data = root
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(unrecognized)?;
    Ok(Balance {
        total: data
            .get("totalBalance")
            .and_then(money_value)
            .ok_or_else(unrecognized)?,
        purchased: optional_money(data, "chargeBalance")?,
        bonus: optional_money(data, "balance")?,
        status: optional_status(data)?,
    })
}

/// Upstream compares `code` as a number, so an integer-valued float such as `20000.0` counts.
#[allow(
    clippy::cast_possible_truncation,
    reason = "the float is integral and within ±2^53, so the cast is exact"
)]
fn code_value(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|value| value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_992.0)
                .map(|value| value as i64)
        }),
        _ => None,
    }
}

fn money_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64().filter(|value| value.is_finite()),
        Value::String(text) => is_plain_decimal(text)
            .then(|| text.parse::<f64>().ok().filter(|value| value.is_finite()))
            .flatten(),
        _ => None,
    }
}

/// Matches `^-?(\d+|\d+\.\d+)$`.
fn is_plain_decimal(text: &str) -> bool {
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    match unsigned.split_once('.') {
        Some((whole, fraction)) => digits(whole) && digits(fraction),
        None => digits(unsigned),
    }
}

fn optional_money(data: &Map<String, Value>, key: &str) -> Result<Option<f64>, ProviderError> {
    match data.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => money_value(value).map(Some).ok_or_else(unrecognized),
    }
}

fn optional_status(data: &Map<String, Value>) -> Result<Option<String>, ProviderError> {
    match data.get("status") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if is_status_token(text) => Ok(Some(text.clone())),
        Some(_) => Err(unrecognized()),
    }
}

/// Upstream `^[A-Za-z0-9_-]{1,32}`, applied to the whole value.
fn is_status_token(text: &str) -> bool {
    (1..=32).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value).and_then(|row| row.with_section_title(SECTION))
}

fn build_result(balance: &Balance, region: Region) -> ProviderFetchResult {
    // A balance has no quota window, so the primary carries no percentage and is
    // hidden on the card. The amount is the primary's detail line, which the brief
    // CLI prints, and also the "balance" detail row that the tray reads.
    let primary = RateWindow::informational(region.money(balance.total))
        .hidden_on_card()
        .with_description_as_detail();
    let usage = UsageSnapshot::new(primary).with_login_method(LOGIN_METHOD);
    let mut rows: Vec<ProviderDisplayDetail> = Vec::new();
    rows.extend(row("balance", "Balance", region.money(balance.total)));
    if let Some(value) = balance.purchased {
        rows.extend(row("purchased", "Purchased", region.money(value)));
    }
    if let Some(value) = balance.bonus {
        rows.extend(row("bonus", "Bonus", region.money(value)));
    }
    if let Some(status) = balance
        .status
        .as_deref()
        .filter(|status| *status != NORMAL_STATUS)
    {
        rows.extend(row("status", "Status", status.to_owned()));
    }
    ProviderFetchResult::new(usage, "api").with_display_details(rows)
}
