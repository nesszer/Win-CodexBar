//! Claude Web API fetcher - uses browser cookies to fetch usage from claude.ai

use chrono::{DateTime, Utc};
use reqwest::{Client, StatusCode, header};
use serde::Deserialize;

use crate::core::{
    CostSnapshot, NamedRateWindow, ProviderDisplayDetail, ProviderError, ProviderFetchResult,
    RateWindow, UsageSnapshot,
};

use super::CLOUDFLARE_CHALLENGE_MESSAGE;
use super::cloud_credits;
use super::duet;
use super::reset_credits::{self, RESET_OPT_IN_QUERY};
use super::spend_window;
use super::subscription_details;
use super::weekly_breakdown;

const CLOUDFLARE_BODY_PREFIX_BYTES: usize = 64 * 1024;
/// Session-lane text for a successful answer with nothing measurable (upstream #4687).
const LIMITS_NOT_AVAILABLE: &str = "Limits not available";
/// Most other organizations probed after an empty first one (upstream #5444).
const FALLBACK_MAX_ORGS: usize = 4;
/// Shared time budget for the fallback organization probes (upstream #5444).
const FALLBACK_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

fn is_cloudflare_challenge_response(
    status: StatusCode,
    headers: &header::HeaderMap,
    body: &[u8],
) -> bool {
    if status != StatusCode::FORBIDDEN {
        return false;
    }

    if headers
        .get("cf-mitigated")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .is_some_and(|value| value.eq_ignore_ascii_case("challenge"))
    {
        return true;
    }

    let prefix = &body[..body.len().min(CLOUDFLARE_BODY_PREFIX_BYTES)];
    std::str::from_utf8(prefix)
        .ok()
        .is_some_and(|text| text.to_ascii_lowercase().contains("just a moment"))
}

fn classify_web_http_error(
    label: &str,
    status: StatusCode,
    headers: &header::HeaderMap,
    body: &[u8],
) -> ProviderError {
    if status == StatusCode::UNAUTHORIZED {
        return ProviderError::AuthRequired;
    }
    if status == StatusCode::FORBIDDEN {
        if is_cloudflare_challenge_response(status, headers, body) {
            return ProviderError::Other(CLOUDFLARE_CHALLENGE_MESSAGE.to_string());
        }
        return ProviderError::AuthRequired;
    }
    ProviderError::Other(format!("Failed to get {label}: {status}"))
}

/// Pass a success through; otherwise read the body and classify the status.
async fn ensure_success(
    response: reqwest::Response,
    label: &str,
) -> Result<reqwest::Response, ProviderError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let response_headers = response.headers().clone();
    let body = response.bytes().await?;
    Err(classify_web_http_error(
        label,
        status,
        &response_headers,
        &body,
    ))
}

/// Read the response body as text, then deserialize as JSON. On failure, include
/// non-sensitive shape metadata so auth redirects, error envelopes, and schema
/// changes are distinguishable without exposing account data in UI/log output.
async fn parse_json_with_body<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    label: &str,
) -> Result<T, ProviderError> {
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = response
        .text()
        .await
        .map_err(|e| ProviderError::Parse(format!("Failed to read {label} response body: {e}")))?;

    serde_json::from_str::<T>(&body).map_err(|e| {
        ProviderError::Parse(format!(
            "Failed to parse {label}: {e} ({})",
            describe_json_body_shape(&body, content_type.as_deref())
        ))
    })
}

fn describe_json_body_shape(body: &str, content_type: Option<&str>) -> String {
    let content_type = content_type.unwrap_or("unknown");
    let body_len = body.len();

    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(serde_json::Value::Object(map)) => {
            let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
            keys.sort_unstable();
            let suffix = if keys.len() > 12 { ", ..." } else { "" };
            let keys = keys.into_iter().take(12).collect::<Vec<_>>().join(", ");
            format!("content_type={content_type}, body_len={body_len}, json_keys=[{keys}{suffix}]")
        }
        Ok(value) => format!(
            "content_type={content_type}, body_len={body_len}, json_type={}",
            json_value_kind(&value)
        ),
        Err(_) => format!("content_type={content_type}, body_len={body_len}, body_kind=non-json"),
    }
}

fn json_value_kind(value: &serde_json::Value) -> &'static str {
    match value {
        serde_json::Value::Null => "null",
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "string",
        serde_json::Value::Array(_) => "array",
        serde_json::Value::Object(_) => "object",
    }
}

/// Claude Web API fetcher
pub struct ClaudeWebApiFetcher {
    client: Client,
    base_url: String,
}

/// Organization info from Claude API
#[derive(Debug, Deserialize)]
struct Organization {
    uuid: String,
    #[allow(
        dead_code,
        reason = "field mirrors the Claude API org payload; deserialized for round-trip fidelity but not read yet"
    )]
    name: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
}

impl Organization {
    fn has_capability(&self, capability: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case(capability))
    }

    /// CodexBar's `isApiOnly` (upstream #5444): the capabilities contain `api`
    /// and not `chat`, compared case-insensitively.
    fn is_api_only(&self) -> bool {
        self.has_capability("api") && !self.has_capability("chat")
    }
}

/// The organization CodexBar 0.84.0 reads usage from
/// (`ClaudeWebAPIFetcher.parseOrganizationResponse`): the first one with the
/// `chat` capability, else the first that is not API-only, else the first.
/// An API (Console) organization has no claude.ai usage and answers 403.
fn select_organization(orgs: Vec<Organization>) -> Option<String> {
    let index = orgs
        .iter()
        .position(|o| o.has_capability("chat"))
        .or_else(|| orgs.iter().position(|o| !o.is_api_only()))
        .unwrap_or(0);
    orgs.into_iter().nth(index).map(|o| o.uuid)
}

/// The fallback candidates besides `chosen` (upstream #5444): chat-capable
/// organizations first, then the others that are not API-only. Each group keeps
/// list order and repeats are dropped, so an organization that cannot hold a
/// chat session never uses up a probe ahead of one that can.
fn fallback_organization_ids(orgs: &[Organization], chosen: &str) -> Vec<String> {
    let chat = orgs.iter().filter(|o| o.has_capability("chat"));
    let other = orgs
        .iter()
        .filter(|o| !o.has_capability("chat") && !o.is_api_only());
    let mut seen = std::collections::HashSet::new();
    chat.chain(other)
        .filter(|o| o.uuid != chosen && seen.insert(o.uuid.as_str()))
        .map(|o| o.uuid.clone())
        .collect()
}

/// Usage response from Claude API.
///
/// Anthropic ships overlapping field names for the design and routines
/// windows (e.g. both `seven_day_design` and `seven_day_omelette` may appear
/// in the same payload). Serde aliases can't accept that — it errors with
/// "duplicate field" if more than one alias is present. We deserialize into
/// a generic map and pick the first alias that yields a non-null value.
#[derive(Debug)]
struct UsageResponse {
    five_hour: Option<UsageWindow>,
    seven_day: Option<UsageWindow>,
    seven_day_opus: Option<UsageWindow>,
    seven_day_sonnet: Option<UsageWindow>,
    seven_day_oauth_apps: Option<UsageWindow>,
    seven_day_design: Option<UsageWindow>,
    seven_day_routines: Option<UsageWindow>,
    extra_usage: Option<ExtraUsageResponse>,
    limits: Vec<super::scoped_weekly::ScopedWeeklyLimit>,
    /// Raw limit-reset block; decoded leniently by `reset_credits` so an
    /// unreadable block never fails the usage windows.
    cedar_ember: Option<serde_json::Value>,
    /// Raw promotional cloud-credits block; decoded leniently by
    /// `cloud_credits`. Display-only, never read by the quota windows.
    iguana_necktie: Option<serde_json::Value>,
    /// Raw weekly Duet-credit block; decoded leniently by `duet`.
    /// Display-only, never read by the quota windows.
    maple_sundial: Option<serde_json::Value>,
    /// Raw weekly product-share block; decoded leniently by `weekly_breakdown`.
    /// Display-only, never read by the quota windows.
    seven_day_breakdown: Option<serde_json::Value>,
}

impl UsageResponse {
    /// A free personal organization answers with no window at all; a Team or
    /// Pro one has at least one window that `build_usage_and_cost` shows: a
    /// `limits[]` session, weekly or scoped weekly entry, the legacy session
    /// or weekly window, a model-specific weekly window, or the OAuth apps or
    /// Routines window. `seven_day_design` is left out because the web card
    /// doesn't show it, and Extra usage spend is not a window.
    fn has_windows(&self) -> bool {
        self.five_hour.is_some()
            || self.seven_day.is_some()
            || self.seven_day_opus.is_some()
            || self.seven_day_sonnet.is_some()
            || self.seven_day_oauth_apps.is_some()
            || self.seven_day_routines.is_some()
            || super::scoped_weekly::session_window(&self.limits).is_some()
            || super::scoped_weekly::weekly_all_window(&self.limits).is_some()
            || !super::scoped_weekly::scoped_weekly_windows(&self.limits).is_empty()
    }

    /// Whether the response carries web data worth keeping for organization
    /// selection: a quota window, or an unexpired valid Duet credit
    /// (upstream #5470).
    fn has_usable_web_data(&self, now: DateTime<Utc>) -> bool {
        self.has_windows() || duet_credit_row(self, now).is_some()
    }
}

/// Display row for the promotional cloud-credits block, when present and valid.
fn cloud_credits_row(usage: &UsageResponse, now: DateTime<Utc>) -> Option<ProviderDisplayDetail> {
    usage
        .iguana_necktie
        .as_ref()
        .and_then(|block| cloud_credits::detail_from_block(block, now))
}

/// Display row for the weekly Duet credit block, when present, valid, and unexpired.
fn duet_credit_row(usage: &UsageResponse, now: DateTime<Utc>) -> Option<ProviderDisplayDetail> {
    usage
        .maple_sundial
        .as_ref()
        .and_then(|block| duet::detail_from_block(block, now))
}

/// Product-share rows for the web snapshot. Shares show only beside the weekly
/// window they split, so a snapshot without a secondary window gets none.
fn weekly_breakdown_rows(
    usage: &UsageResponse,
    snapshot: &UsageSnapshot,
) -> Vec<ProviderDisplayDetail> {
    weekly_breakdown::detail_rows(
        usage.seven_day_breakdown.as_ref(),
        snapshot.secondary.is_some(),
    )
}

impl<'de> Deserialize<'de> for UsageResponse {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map: std::collections::HashMap<String, serde_json::Value> =
            std::collections::HashMap::deserialize(deserializer)?;

        let take = |map: &mut std::collections::HashMap<String, serde_json::Value>,
                    keys: &[&str]|
         -> Result<Option<UsageWindow>, D::Error> {
            for key in keys {
                if let Some(value) = map.remove(*key) {
                    if value.is_null() {
                        continue;
                    }
                    let window: UsageWindow =
                        serde_json::from_value(value).map_err(serde::de::Error::custom)?;
                    return Ok(Some(window));
                }
            }
            Ok(None)
        };

        Ok(UsageResponse {
            five_hour: take(&mut map, &["five_hour"])?,
            seven_day: take(&mut map, &["seven_day"])?,
            seven_day_opus: take(&mut map, &["seven_day_opus"])?,
            seven_day_sonnet: take(&mut map, &["seven_day_sonnet"])?,
            seven_day_oauth_apps: take(
                &mut map,
                &[
                    "seven_day_oauth_apps",
                    "seven_day_claude_oauth_apps",
                    "oauth_apps",
                    "oauth",
                ],
            )?,
            seven_day_design: take(
                &mut map,
                &[
                    "seven_day_design",
                    "seven_day_claude_design",
                    "claude_design",
                    "design",
                    "seven_day_omelette",
                    "omelette",
                    "omelette_promotional",
                ],
            )?,
            seven_day_routines: take(
                &mut map,
                &[
                    "seven_day_routines",
                    "seven_day_claude_routines",
                    "claude_routines",
                    "routines",
                    "routine",
                    "seven_day_cowork",
                    "cowork",
                ],
            )?,
            // Entry by entry: one malformed limit must not hide its siblings.
            limits: map
                .remove("limits")
                .map(super::scoped_weekly::limits_from_value)
                .unwrap_or_default(),
            extra_usage: map
                .remove("extra_usage")
                .filter(|value| !value.is_null())
                .map(serde_json::from_value)
                .transpose()
                .map_err(serde::de::Error::custom)?,
            cedar_ember: map.remove("cedar_ember"),
            iguana_necktie: map.remove("iguana_necktie"),
            maple_sundial: map.remove("maple_sundial"),
            seven_day_breakdown: map.remove("seven_day_breakdown"),
        })
    }
}

/// A usage window from the API
#[derive(Debug, Deserialize)]
struct UsageWindow {
    utilization: Option<f64>,

    #[serde(rename = "resets_at")]
    resets_at: Option<String>,
}

/// Extra usage (credits) response
#[derive(Debug, Clone, Deserialize)]
struct ExtraUsageResponse {
    #[serde(rename = "monthly_credit_limit")]
    monthly_credit_limit: Option<f64>,

    #[serde(rename = "used_credits")]
    used_credits: Option<f64>,

    currency: Option<String>,

    #[serde(rename = "is_enabled")]
    is_enabled: Option<bool>,
}

/// Account info response
#[derive(Debug, Deserialize)]
struct AccountResponse {
    email_address: Option<String>,

    #[serde(default)]
    memberships: Vec<AccountMembership>,
}

#[derive(Debug, Deserialize)]
struct AccountMembership {
    organization: Option<AccountOrganization>,
}

#[derive(Debug, Deserialize)]
struct AccountOrganization {
    uuid: Option<String>,
    rate_limit_tier: Option<String>,
}

impl AccountResponse {
    /// Plan tier of the chosen organization's membership (upstream #5444).
    /// Another organization's membership never supplies the plan, and without
    /// one for the chosen organization there is no plan tier.
    fn plan_tier(&self, org_id: &str) -> Option<&str> {
        self.memberships
            .iter()
            .find(|m| {
                m.organization
                    .as_ref()
                    .and_then(|o| o.uuid.as_deref())
                    .is_some_and(|uuid| uuid.trim() == org_id)
            })
            .and_then(|m| m.organization.as_ref())
            .and_then(|o| o.rate_limit_tier.as_deref())
    }

    fn is_member_of(&self, org_id: &str) -> bool {
        self.memberships.iter().any(|membership| {
            membership
                .organization
                .as_ref()
                .and_then(|organization| organization.uuid.as_deref())
                .is_some_and(|uuid| uuid.trim() == org_id)
        })
    }
}

impl ClaudeWebApiFetcher {
    const DEFAULT_BASE_URL: &'static str = "https://claude.ai/api";

    /// Create a new fetcher
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .expect("Failed to create HTTP client"),
            base_url: Self::DEFAULT_BASE_URL.to_string(),
        }
    }

    #[cfg(test)]
    pub(super) fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Fetch usage using browser cookies or env-var session key
    pub async fn fetch_with_cookies(&self) -> Result<ProviderFetchResult, ProviderError> {
        self.fetch_with_cookies_with_credits(true).await
    }

    /// Fetch usage with the env-var session key alone, if one is set.
    pub(super) async fn fetch_with_env_session_key(
        &self,
        include_credits: bool,
    ) -> Option<Result<ProviderFetchResult, ProviderError>> {
        let session_key = Self::resolve_session_key_from_env()?;
        tracing::debug!("Using Claude session key from environment variable");
        let cookie_header = format!("sessionKey={session_key}");
        Some(
            self.fetch_with_cookie_header_with_credits(&cookie_header, include_credits)
                .await,
        )
    }

    /// Fetch usage using browser cookies or env-var session key, optionally
    /// including optional credit rows such as the weekly Duet credit.
    pub async fn fetch_with_cookies_with_credits(
        &self,
        include_credits: bool,
    ) -> Result<ProviderFetchResult, ProviderError> {
        if let Some(result) = self.fetch_with_env_session_key(include_credits).await {
            return result;
        }

        let domains = [
            "claude.ai",
            "claude.com",
            "console.anthropic.com",
            "anthropic.com",
        ];

        use crate::browser::cookie_cache::CookieHeaderCache;
        let mut sessions = crate::providers::unscoped_browser_cookie_sessions(&domains);
        let cached = CookieHeaderCache::load(crate::core::ProviderId::Claude)
            .map(|entry| entry.cookie_header);
        self.fetch_live_session_first_with_credits(
            &mut sessions,
            cached,
            |cookie_header| {
                let _stored = CookieHeaderCache::store(
                    crate::core::ProviderId::Claude,
                    cookie_header,
                    "browser",
                );
            },
            || CookieHeaderCache::clear(crate::core::ProviderId::Claude),
            |sessions| sessions.exhaustion_error(),
            include_credits,
        )
        .await
    }

    /// The session the browser holds right now wins over the saved one: it
    /// carries the account and `lastActiveOrg` the user works in today, while
    /// the saved header stays valid for claude.ai long after the user switched
    /// account or organization. The saved header is only the fallback for a
    /// browser that cannot be read (locked or encrypted cookie store, no
    /// browser), so reading the browser never needs to succeed.
    async fn fetch_live_session_first<I: Iterator<Item = String>>(
        &self,
        sessions: &mut I,
        cached: Option<String>,
        store: impl FnOnce(&str),
        clear: impl FnOnce(),
        no_session_error: impl FnOnce(&I) -> ProviderError,
    ) -> Result<ProviderFetchResult, ProviderError> {
        self.fetch_live_session_first_with_credits(
            sessions,
            cached,
            store,
            clear,
            no_session_error,
            true,
        )
        .await
    }

    async fn fetch_live_session_first_with_credits<I: Iterator<Item = String>>(
        &self,
        sessions: &mut I,
        cached: Option<String>,
        store: impl FnOnce(&str),
        clear: impl FnOnce(),
        no_session_error: impl FnOnce(&I) -> ProviderError,
        include_credits: bool,
    ) -> Result<ProviderFetchResult, ProviderError> {
        // A signed-out browser session moves on to the next browser's session.
        let mut rejected = None;
        for cookie_header in sessions.by_ref() {
            // App-Bound Encryption can leave `sessionKey` unreadable while
            // other cookies stay readable. Such a header is no live session,
            // so it must not block the saved header below.
            if cookie_value(&cookie_header, "sessionKey").is_none() {
                continue;
            }
            match self
                .fetch_with_cookie_header_with_credits(&cookie_header, include_credits)
                .await
            {
                Ok(result) => {
                    store(&cookie_header);
                    return Ok(result);
                }
                Err(error) if is_cookie_authentication_failure(&error) => rejected = Some(error),
                Err(error) => return Err(error),
            }
        }
        if let Some(error) = rejected {
            return Err(error);
        }
        let Some(cached) = cached else {
            return Err(no_session_error(sessions));
        };
        // A challenge is a network-path failure, not evidence that the saved
        // session is invalid: keep it and only drop it for an ordinary auth
        // response.
        match self
            .fetch_with_cookie_header_with_credits(&cached, include_credits)
            .await
        {
            Err(error) if is_cookie_authentication_failure(&error) => {
                clear();
                Err(error)
            }
            other => other,
        }
    }

    /// Fetch usage with a provided cookie header
    pub async fn fetch_with_cookie_header(
        &self,
        cookie_header: &str,
    ) -> Result<ProviderFetchResult, ProviderError> {
        self.fetch_with_cookie_header_with_credits(cookie_header, true)
            .await
    }

    /// Fetch usage with a provided cookie header, optionally including
    /// optional credit rows such as the weekly Duet credit.
    pub async fn fetch_with_cookie_header_with_credits(
        &self,
        cookie_header: &str,
        include_credits: bool,
    ) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching Claude usage via web API");

        let headers = Self::build_headers(cookie_header);
        let now = Utc::now();

        // Step 1: Get organization ID
        let org_id = self.get_organization_id(cookie_header, &headers).await?;
        tracing::debug!("Got organization ID: {}", org_id);

        // Step 2: Fetch usage data. A Free plus a Team login can pick the Free
        // organization, which has no window: then up to FALLBACK_MAX_ORGS other
        // organizations are probed, chat-capable first, within FALLBACK_BUDGET, and
        // the first with windows is read. The probes stop on a 429 from the
        // primary billing or a fallback usage request. A `lastActiveOrg` cookie
        // is the user's own choice and stays, and so does a spend-only
        // organization, whose Extra usage cap becomes its meter.
        let mut org_id = org_id;
        let mut usage = self.get_usage(&org_id, &headers).await?;
        let mut first_extra_usage = None;
        let mut billing_limited = false;
        if !usage.has_usable_web_data(now) && cookie_value(cookie_header, "lastActiveOrg").is_none()
        {
            let first_org = org_id.clone();
            let (extra, limited) = self.extra_usage_for(&org_id, &headers, &usage).await;
            billing_limited = limited;
            if !billing_limited && !has_spend_cap(extra.as_ref()) {
                let deadline = std::time::Instant::now() + FALLBACK_BUDGET;
                let listed = tokio::time::timeout(
                    deadline.saturating_duration_since(std::time::Instant::now()),
                    self.other_organization_ids(&org_id, &headers),
                )
                .await
                .unwrap_or_default();
                for other in listed.into_iter().take(FALLBACK_MAX_ORGS) {
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    match tokio::time::timeout(remaining, self.get_usage(&other, &headers)).await {
                        Ok(Ok(other_usage)) if other_usage.has_usable_web_data(now) => {
                            org_id = other;
                            usage = other_usage;
                            break;
                        }
                        Ok(Err(error)) if is_rate_limited(&error) => break,
                        // A Cloudflare challenge on a fallback ends the fetch (upstream #5444).
                        Ok(Err(error)) if is_cloudflare_challenge(&error) => return Err(error),
                        Ok(_) => {}
                        Err(_) => break,
                    }
                }
            }
            first_extra_usage = Some((first_org, extra));
        }

        // Step 3: Fetch extra usage (credits) - optional
        let extra_usage = match first_extra_usage {
            Some((first_org, extra)) if first_org == org_id => extra,
            _ => {
                let (extra, limited) = self.extra_usage_for(&org_id, &headers, &usage).await;
                billing_limited |= limited;
                extra
            }
        };

        // Step 4: Fetch account info - optional
        let account = self.get_account_info(&headers).await.ok();

        let (mut snapshot, mut cost) = self.build_usage_and_cost(&usage, extra_usage);

        if let Some(acc) = &account {
            if let Some(email) = &acc.email_address {
                snapshot = snapshot.with_email(email.clone());
            }
            if let Some(label) = acc.plan_tier(&org_id).and_then(super::claude_plan_label) {
                snapshot = snapshot.with_login_method(label);
            }
        }

        let breakdown_rows = weekly_breakdown_rows(&usage, &snapshot);
        let mut result = ProviderFetchResult::new(snapshot, "web")
            .with_display_detail(cloud_credits_row(&usage, now))
            .with_display_details(breakdown_rows);
        if include_credits {
            result = result.with_display_detail(duet_credit_row(&usage, now));
        }

        // Display-only limit-reset inventory (never persisted).
        if let Some(item) = usage
            .cedar_ember
            .as_ref()
            .and_then(|block| reset_credits::inventory_from_block(block, Utc::now()))
        {
            result = result.with_inventory_item(item);
        }

        // Best-effort prepaid Extra usage balance (non-fatal).
        // Gate: cookie session is already available on this path; skip only when
        // cookie source is explicitly off.
        let settings = crate::settings::Settings::load();
        let cookie_source = settings.claude_cookie_source();
        let cookie_source_on = !cookie_source.eq_ignore_ascii_case("off");
        if cookie_source_on
            && !billing_limited
            && let Some(balance) = self.get_prepaid_credits(&org_id, &headers).await
        {
            cost = Some(apply_prepaid_balance(balance, cost));
        }

        mark_limits_unavailable_without_quota(&mut result.usage, cost.as_ref());

        if let Some(cost) = cost {
            result = result.with_cost(cost);
        }

        // Best-effort plan renewal / expiration dates, only for an organization
        // the authenticated account is a member of.
        if cookie_source_on
            && account
                .as_ref()
                .is_some_and(|account| account.is_member_of(&org_id))
            && let Some(metadata) = self.get_subscription_details(&org_id, &headers).await
            && !metadata.is_empty()
        {
            result.usage = result.usage.with_subscription(Some(metadata));
        }

        Ok(result)
    }

    fn build_headers(cookie_header: &str) -> reqwest::header::HeaderMap {
        use reqwest::header::HeaderValue;

        let mut headers = reqwest::header::HeaderMap::new();
        if let Ok(cookie) = HeaderValue::from_str(cookie_header) {
            headers.insert(header::COOKIE, cookie);
        }
        headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://claude.ai"),
        );
        headers.insert(
            header::REFERER,
            HeaderValue::from_static("https://claude.ai/settings/usage"),
        );
        headers.insert(
            header::USER_AGENT,
            HeaderValue::from_static(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/144.0.0.0 Safari/537.36",
            ),
        );
        headers.insert(
            reqwest::header::HeaderName::from_static("anthropic-client-platform"),
            HeaderValue::from_static("web_claude_ai"),
        );

        headers
    }

    fn resolve_session_key_from_env() -> Option<String> {
        for env_name in ["CLAUDE_AI_SESSION_KEY", "CLAUDE_WEB_SESSION_KEY"] {
            let Ok(value) = std::env::var(env_name) else {
                continue;
            };

            let trimmed = value.trim();
            if trimmed.is_empty() {
                continue;
            }

            let normalized = trimmed
                .strip_prefix("sessionKey=")
                .unwrap_or(trimmed)
                .trim();

            if !normalized.is_empty() {
                return Some(normalized.to_string());
            }
        }

        None
    }

    /// Get the organization ID
    async fn get_organization_id(
        &self,
        cookie_header: &str,
        headers: &reqwest::header::HeaderMap,
    ) -> Result<String, ProviderError> {
        if let Some(org_id) = cookie_value(cookie_header, "lastActiveOrg") {
            return Ok(org_id);
        }

        let url = format!("{}/organizations", self.base_url);
        let response = ensure_success(self.get(&url, headers).await?, "organizations").await?;
        let orgs: Vec<Organization> = parse_json_with_body(response, "organizations").await?;

        select_organization(orgs)
            .ok_or_else(|| ProviderError::Parse("No organizations found".to_string()))
    }

    /// The fallback candidates besides `chosen`, in CodexBar's order; empty
    /// when the list cannot be read.
    async fn other_organization_ids(
        &self,
        chosen: &str,
        headers: &reqwest::header::HeaderMap,
    ) -> Vec<String> {
        let url = format!("{}/organizations", self.base_url);
        match self
            .get_json::<Vec<Organization>>(&url, headers, "organizations")
            .await
        {
            Ok(orgs) => fallback_organization_ids(&orgs, chosen),
            Err(_) => Vec::new(),
        }
    }

    /// Get usage data.
    ///
    /// The first request opts in to the `cedar_ember` limit-reset block. A
    /// surface-specific rejection may reject only that opt-in, so any other
    /// status is retried once on the plain URL. Success, 401, 429, and a
    /// Cloudflare challenge keep their normal handling without a retry.
    async fn get_usage(
        &self,
        org_id: &str,
        headers: &reqwest::header::HeaderMap,
    ) -> Result<UsageResponse, ProviderError> {
        let url = format!("{}/organizations/{}/usage", self.base_url, org_id);
        let opted_in = self
            .get(&format!("{url}?{RESET_OPT_IN_QUERY}"), headers)
            .await?;

        let response = match opted_in.status() {
            StatusCode::OK | StatusCode::UNAUTHORIZED | StatusCode::TOO_MANY_REQUESTS => opted_in,
            StatusCode::FORBIDDEN => {
                let response_headers = opted_in.headers().clone();
                let body = opted_in.bytes().await?;
                if is_cloudflare_challenge_response(StatusCode::FORBIDDEN, &response_headers, &body)
                {
                    return Err(classify_web_http_error(
                        "usage",
                        StatusCode::FORBIDDEN,
                        &response_headers,
                        &body,
                    ));
                }
                self.get(&url, headers).await?
            }
            _ => self.get(&url, headers).await?,
        };

        parse_json_with_body(ensure_success(response, "usage").await?, "usage").await
    }

    async fn get(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
    ) -> Result<reqwest::Response, ProviderError> {
        Ok(self.client.get(url).headers(headers.clone()).send().await?)
    }

    /// GET and parse JSON. Unlike [`ensure_success`], a failure reports only
    /// the status, without reading the body or mapping 401/403 to auth.
    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        label: &str,
    ) -> Result<T, ProviderError> {
        let response = self.get(url, headers).await?;
        if !response.status().is_success() {
            return Err(ProviderError::Other(format!(
                "Failed to get {label}: {}",
                response.status()
            )));
        }
        parse_json_with_body(response, label).await
    }

    /// Extra usage for `org_id`: the spend-limit endpoint, else the block in
    /// its usage response. `None` when neither answers. The flag is true when
    /// the spend-limit endpoint answered 429.
    async fn extra_usage_for(
        &self,
        org_id: &str,
        headers: &reqwest::header::HeaderMap,
        usage: &UsageResponse,
    ) -> (Option<ExtraUsageResponse>, bool) {
        match self.get_extra_usage(org_id, headers).await {
            Ok(extra) => (Some(extra), false),
            Err(error) => (usage.extra_usage.clone(), is_rate_limited(&error)),
        }
    }

    /// Get extra usage (credits)
    async fn get_extra_usage(
        &self,
        org_id: &str,
        headers: &reqwest::header::HeaderMap,
    ) -> Result<ExtraUsageResponse, ProviderError> {
        let url = format!(
            "{}/organizations/{}/overage_spend_limit",
            self.base_url, org_id
        );
        self.get_json(&url, headers, "extra usage").await
    }

    /// Best-effort prepaid Extra usage balance. Non-fatal on any failure.
    async fn get_prepaid_credits(
        &self,
        org_id: &str,
        headers: &reqwest::header::HeaderMap,
    ) -> Option<PrepaidBalance> {
        let url = format!("{}/organizations/{}/prepaid/credits", self.base_url, org_id);

        let response = self
            .client
            .get(&url)
            .headers(headers.clone())
            .timeout(std::time::Duration::from_secs(15))
            .send()
            .await
            .ok()?;

        if !response.status().is_success() {
            return None;
        }

        let body = response.text().await.ok()?;
        parse_prepaid_balance(&body)
    }

    /// Best-effort subscription dates with a two-second budget. Non-fatal.
    async fn get_subscription_details(
        &self,
        org_id: &str,
        headers: &reqwest::header::HeaderMap,
    ) -> Option<crate::core::SubscriptionMetadata> {
        let url = format!(
            "{}/organizations/{}/subscription_details",
            self.base_url, org_id
        );
        let response = self
            .client
            .get(&url)
            .headers(headers.clone())
            .timeout(std::time::Duration::from_secs(2))
            .send()
            .await
            .ok()?;
        if response.status() != StatusCode::OK {
            return None;
        }
        let body = response.text().await.ok()?;
        subscription_details::parse(&body)
    }

    /// Get account info
    async fn get_account_info(
        &self,
        headers: &reqwest::header::HeaderMap,
    ) -> Result<AccountResponse, ProviderError> {
        let url = format!("{}/account", self.base_url);
        self.get_json(&url, headers, "account").await
    }

    /// Convert a usage window to a RateWindow
    fn to_rate_window(&self, window: &UsageWindow, window_minutes: Option<u32>) -> RateWindow {
        // `utilization` is already expressed in percent units: `1.0` means 1%,
        // not 100%. Treating values <= 1 as fractions reported a 1% session as a
        // fully consumed quota.
        let used_percent = window.utilization.unwrap_or(0.0);

        let resets_at = window
            .resets_at
            .as_ref()
            .and_then(|s| Self::parse_iso8601(s));

        let reset_description = resets_at.map(Self::format_reset_time);

        RateWindow::with_details(used_percent, window_minutes, resets_at, reset_description)
    }

    /// Build (primary, secondary, model_specific) rate windows from a usage
    /// response, applying the limits[]-over-legacy preference chain.
    ///
    /// Extracted so the exact chain tested in `issue_279_session_limits_win_*`
    /// and `session_falls_back_*` is the same code production runs — no
    /// duplicated inline copy in tests can silently drift.
    fn build_rate_windows(
        &self,
        usage: &UsageResponse,
    ) -> (RateWindow, Option<RateWindow>, Option<RateWindow>) {
        // Prefer limits[] session over legacy five_hour (mirrors the weekly
        // lane preferring weekly_all over seven_day). A stale
        // five_hour.utilization can transiently report 1.0 (100%) right after
        // a window rollover while the limits[] entry already reflects the
        // fresh value (#279, same bug class as #210). When both are absent,
        // fall back to the informational 5h placeholder below.
        let primary = super::scoped_weekly::session_window(&usage.limits)
            .or_else(|| {
                usage
                    .five_hour
                    .as_ref()
                    .map(|w| self.to_rate_window(w, Some(300))) // 5 hours = 300 minutes
            })
            .unwrap_or_else(RateWindow::no_active_session);

        // Prefer limits[] weekly_all over legacy seven_day (same as OAuth path).
        let secondary = super::scoped_weekly::weekly_all_window(&usage.limits).or_else(|| {
            usage
                .seven_day
                .as_ref()
                .map(|w| self.to_rate_window(w, Some(10080))) // 7 days = 10080 minutes
        });

        let model_specific = usage
            .seven_day_opus
            .as_ref()
            .or(usage.seven_day_sonnet.as_ref())
            .map(|w| self.to_rate_window(w, Some(10080)));

        (primary, secondary, model_specific)
    }

    /// Compose the usage snapshot and Extra usage cost from one usage response.
    ///
    /// A spend-only account (a capped monthly spend with no session, weekly,
    /// model, or scoped lane) has its cap projected into the primary meter.
    /// Quota accounts keep their lanes and cost unchanged.
    fn build_usage_and_cost(
        &self,
        usage: &UsageResponse,
        extra_usage: Option<ExtraUsageResponse>,
    ) -> (UsageSnapshot, Option<CostSnapshot>) {
        let (primary, secondary, model_specific) = self.build_rate_windows(usage);

        let mut snapshot = UsageSnapshot::new(primary);

        if let Some(s) = secondary {
            snapshot = snapshot.with_secondary(s);
        }

        if let Some(m) = model_specific {
            snapshot = snapshot.with_model_specific(m);
        }

        append_web_extra_windows(
            &mut snapshot,
            usage
                .seven_day_oauth_apps
                .as_ref()
                .map(|w| self.to_rate_window(w, Some(10080))),
            super::scoped_weekly::scoped_weekly_windows(&usage.limits),
            usage
                .seven_day_routines
                .as_ref()
                .map(|w| self.to_rate_window(w, Some(10080))),
        );
        if super::weekly_only::has_measured_weekly_quota(&reported_lanes(&snapshot, usage)) {
            super::weekly_only::hide_session_placeholder(&mut snapshot);
        }

        let mut cost = web_extra_cost(extra_usage);
        if let Some(cost) = cost.as_mut() {
            spend_window::project_spend_only(&mut snapshot, cost);
        }

        (snapshot, cost)
    }

    /// Parse ISO8601 date string
    fn parse_iso8601(s: &str) -> Option<DateTime<Utc>> {
        DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|dt| dt.with_timezone(&Utc))
            .or_else(|| {
                chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f")
                    .ok()
                    .map(|ndt| ndt.and_utc())
            })
    }

    /// Format reset time for display
    fn format_reset_time(dt: DateTime<Utc>) -> String {
        dt.format("%b %-d at %-I:%M%p").to_string()
    }
}

impl Default for ClaudeWebApiFetcher {
    fn default() -> Self {
        Self::new()
    }
}

fn is_cookie_authentication_failure(error: &ProviderError) -> bool {
    matches!(error, ProviderError::AuthRequired)
}

fn cookie_value(cookie_header: &str, name: &str) -> Option<String> {
    cookie_header.split(';').find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        if key.trim() != name {
            return None;
        }
        let value = value.trim();
        if value.is_empty() {
            None
        } else {
            Some(value.to_string())
        }
    })
}

#[derive(Debug, Clone, PartialEq)]
struct PrepaidBalance {
    amount_dollars: f64,
    currency_code: String,
}

#[derive(Debug, Deserialize)]
struct PrepaidCreditsResponse {
    amount: f64,
    currency: String,
}

/// Parse `{ amount: cents, currency }` → dollars when finite ≥ 0.
fn parse_prepaid_balance(body: &str) -> Option<PrepaidBalance> {
    let response: PrepaidCreditsResponse = serde_json::from_str(body).ok()?;
    if !response.amount.is_finite() || response.amount < 0.0 {
        return None;
    }
    let currency = response.currency.trim().to_ascii_uppercase();
    if currency.is_empty() {
        return None;
    }
    Some(PrepaidBalance {
        amount_dollars: response.amount / 100.0,
        currency_code: currency,
    })
}

/// Whether a failed web request was the Cloudflare challenge.
fn is_cloudflare_challenge(error: &ProviderError) -> bool {
    matches!(error, ProviderError::Other(message) if message.as_str() == CLOUDFLARE_CHALLENGE_MESSAGE)
}

/// Whether a failed web request was answered with HTTP 429. `get_json` reports
/// it as `Failed to get <label>: 429 Too Many Requests`.
fn is_rate_limited(error: &ProviderError) -> bool {
    let status = StatusCode::TOO_MANY_REQUESTS.to_string();
    matches!(error, ProviderError::Other(message) if message.ends_with(status.as_str()))
}

/// Whether `extra` carries the capped monthly spend that
/// `spend_window::project_spend_only` turns into a meter.
fn has_spend_cap(extra: Option<&ExtraUsageResponse>) -> bool {
    web_extra_cost(extra.cloned())
        .as_ref()
        .and_then(spend_window::monthly_cap_meter)
        .is_some()
}

/// Monthly Extra usage cost from the web credits block (cents → dollars).
/// `None` when Extra usage is disabled or absent.
fn web_extra_cost(extra: Option<ExtraUsageResponse>) -> Option<CostSnapshot> {
    let extra = extra?;
    if !extra.is_enabled.unwrap_or(false) {
        return None;
    }
    let used_cents = extra.used_credits.unwrap_or(0.0);
    let limit_cents = extra.monthly_credit_limit;
    let currency = extra.currency.unwrap_or_else(|| "USD".to_string());

    let mut cost = CostSnapshot::new(
        used_cents / 100.0, // Convert cents to dollars
        currency,
        "Monthly",
    );

    if let Some(limit) = limit_cents {
        cost = cost.with_limit(limit / 100.0);
    }
    Some(cost)
}

/// Attach prepaid balance onto an existing same-currency cost, otherwise create
/// an "Extra usage" snapshot carrying only the balance.
fn apply_prepaid_balance(balance: PrepaidBalance, existing: Option<CostSnapshot>) -> CostSnapshot {
    match existing {
        Some(cost)
            if cost
                .currency_code
                .eq_ignore_ascii_case(&balance.currency_code) =>
        {
            cost.with_balance(balance.amount_dollars)
        }
        _ => CostSnapshot::new(0.0, balance.currency_code, "Extra usage")
            .with_balance(balance.amount_dollars),
    }
}

/// Upstream #4687: a successful web answer with no measured quota window and no
/// spend (Claude Free returns null `five_hour` and `seven_day`) is limits
/// unavailable, not an idle session. Any measured lane or any cost (including a
/// prepaid balance) keeps the existing presentation.
fn mark_limits_unavailable_without_quota(usage: &mut UsageSnapshot, cost: Option<&CostSnapshot>) {
    let has_measured_quota = !usage.primary.is_informational
        || usage.secondary.is_some()
        || usage.model_specific.is_some()
        || usage.tertiary.is_some()
        || !usage.extra_rate_windows.is_empty();
    if has_measured_quota || cost.is_some() {
        return;
    }
    usage.primary = RateWindow::informational(LIMITS_NOT_AVAILABLE).placeholder();
}

/// Web keeps `seven_day_oauth_apps` as its own lane; upstream folds it into weekly.
pub(super) const OAUTH_APPS_WINDOW_ID: &str = "claude-oauth-apps";

/// The snapshot as the weekly-only rule sees it: a legacy lane whose
/// `utilization` is absent converts to 0% but reports nothing, so it is
/// marked unknown here. An explicit 0 still counts. The snapshot itself keeps
/// its lanes unchanged for every other consumer.
fn reported_lanes(snapshot: &UsageSnapshot, usage: &UsageResponse) -> UsageSnapshot {
    let unreported = |window: Option<&UsageWindow>| window.is_some_and(|w| w.utilization.is_none());
    let mut view = snapshot.clone();
    if super::scoped_weekly::weekly_all_window(&usage.limits).is_none()
        && unreported(usage.seven_day.as_ref())
        && let Some(secondary) = view.secondary.as_mut()
    {
        secondary.usage_known = false;
    }
    if unreported(
        usage
            .seven_day_opus
            .as_ref()
            .or(usage.seven_day_sonnet.as_ref()),
    ) && let Some(model) = view.model_specific.as_mut()
    {
        model.usage_known = false;
    }
    if unreported(usage.seven_day_oauth_apps.as_ref()) {
        for extra in &mut view.extra_rate_windows {
            if extra.id == OAUTH_APPS_WINDOW_ID {
                extra.window.usage_known = false;
            }
        }
    }
    view
}

/// Push extras in upstream order: oauth-apps → scoped weekly → routines when present.
fn append_web_extra_windows(
    snapshot: &mut UsageSnapshot,
    oauth_apps: Option<RateWindow>,
    scoped_weekly: Vec<NamedRateWindow>,
    routines: Option<RateWindow>,
) {
    if let Some(window) = oauth_apps {
        snapshot.extra_rate_windows.push(NamedRateWindow::new(
            OAUTH_APPS_WINDOW_ID,
            "OAuth apps",
            window,
        ));
    }
    snapshot.extra_rate_windows.extend(scoped_weekly);
    if let Some(window) = routines {
        snapshot.extra_rate_windows.push(NamedRateWindow::new(
            "claude-routines",
            "Daily Routines",
            window,
        ));
    }
}

#[cfg(test)]
#[path = "web_api_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "cloudflare_tests.rs"]
mod cloudflare_tests;

#[cfg(test)]
#[path = "reset_opt_in_tests.rs"]
mod reset_opt_in_tests;

#[cfg(test)]
#[path = "subscription_details_wire_tests.rs"]
mod subscription_details_wire_tests;

#[cfg(test)]
#[path = "live_session_tests.rs"]
mod live_session_tests;

#[cfg(test)]
#[path = "web_api_properties.rs"]
mod properties;

#[cfg(test)]
mod duet_tests {
    use super::*;
    use crate::providers::test_support::mock_response_expect;
    use chrono::TimeZone;

    const DUET_PAYLOAD: &str = r#"{
        "five_hour": {"utilization": 12},
        "seven_day": {"utilization": 34},
        "iguana_necktie": {"limit_dollars": 100, "remaining_dollars": 75},
        "maple_sundial": {
            "started": true,
            "listed_only": true,
            "limit_dollars": 500,
            "remaining_dollars": 375.25,
            "resets_at": "2099-12-12T14:00:00+00:00",
            "ends_at": "2100-01-09T07:59:59+00:00"
        }
    }"#;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap()
    }

    #[test]
    fn web_fixture_publishes_duet_beside_cloud_credits_and_keeps_windows() {
        let usage: UsageResponse = serde_json::from_str(DUET_PAYLOAD).unwrap();
        assert!(usage.has_windows());

        let fetcher = ClaudeWebApiFetcher::new();
        let (primary, secondary, _) = fetcher.build_rate_windows(&usage);
        assert_eq!(primary.used_percent, 12.0);
        assert_eq!(secondary.expect("weekly window").used_percent, 34.0);

        let cloud = cloud_credits_row(&usage, now()).expect("cloud credits row");
        assert_eq!(cloud.title(), "Cloud credits");
        assert_eq!(cloud.value(), "$75.00 of $100.00 remaining");
        let progress = cloud.progress().expect("cloud progress");
        assert_eq!(progress.used(), 25.0);
        assert_eq!(progress.total(), 100.0);

        let duet = duet_credit_row(&usage, now()).expect("duet row");
        assert_eq!(duet.id(), "claude-duet-credit");
        assert_eq!(duet.title(), "Claude Duet credit");
        assert_eq!(duet.value(), "$375.25 of $500.00 remaining");
        assert_eq!(duet.secondary_value(), Some("Resets 2099-12-12"));
        let progress = duet.progress().expect("duet progress");
        assert_eq!(progress.used(), 124.75);
        assert_eq!(progress.total(), 500.0);
    }

    #[test]
    fn invalid_duet_blocks_do_not_break_normal_usage() {
        let blocks = [
            "null",
            "{}",
            "[]",
            r#"{"started":false,"limit_dollars":500,"remaining_dollars":500,"resets_at":"2099-12-12T14:00:00Z","ends_at":"2100-01-09T07:59:59Z"}"#,
            r#"{"started":true,"limit_dollars":500,"remaining_dollars":501,"resets_at":"2099-12-12T14:00:00Z","ends_at":"2100-01-09T07:59:59Z"}"#,
            r#"{"started":true,"limit_dollars":0,"remaining_dollars":0,"resets_at":"2099-12-12T14:00:00Z","ends_at":"2100-01-09T07:59:59Z"}"#,
            r#"{"started":true,"limit_dollars":500,"remaining_dollars":100,"resets_at":"not-a-date","ends_at":"2100-01-09T07:59:59Z"}"#,
        ];
        let fetcher = ClaudeWebApiFetcher::new();
        for block in blocks {
            let payload =
                format!(r#"{{"five_hour":{{"utilization":12}},"maple_sundial":{block}}}"#);
            let usage: UsageResponse = serde_json::from_str(&payload).unwrap();
            assert!(duet_credit_row(&usage, now()).is_none(), "accepted {block}");
            let (primary, _, _) = fetcher.build_rate_windows(&usage);
            assert_eq!(primary.used_percent, 12.0, "{block}");
        }
    }

    #[test]
    fn zero_remaining_duet_shows_expires_and_disappears_at_promotion_end() {
        let payload = r#"{"maple_sundial":{"started":true,"limit_dollars":500,"remaining_dollars":0,"resets_at":"2100-01-12T14:00:00Z","ends_at":"2100-01-09T07:59:59Z"}}"#;
        let usage: UsageResponse = serde_json::from_str(payload).unwrap();
        let before_end = Utc.with_ymd_and_hms(2100, 1, 9, 7, 59, 58).unwrap();
        let row = duet_credit_row(&usage, before_end).expect("zero credit row");
        assert_eq!(row.value(), "$0.00 of $500.00 remaining");
        assert_eq!(row.secondary_value(), Some("Expires 2100-01-09"));
        assert_eq!(row.progress().expect("progress").used(), 500.0);
        let ends_at = Utc.with_ymd_and_hms(2100, 1, 9, 7, 59, 59).unwrap();
        assert!(duet_credit_row(&usage, ends_at).is_none());
    }

    async fn fetch_org_selection(active: bool, include_credits: bool) -> ProviderFetchResult {
        let reset = if active {
            "2099-12-12T14:00:00Z"
        } else {
            "2000-12-12T14:00:00Z"
        };
        let personal_payload = format!(
            r#"{{"maple_sundial":{{"started":true,"limit_dollars":500,"remaining_dollars":375.25,"resets_at":"{reset}","ends_at":"2100-01-09T07:59:59Z"}}}}"#
        );
        let mut server = mockito::Server::new_async().await;
        let list = mock_response_expect(
            &mut server,
            "GET",
            "/organizations",
            200,
            r#"[{"uuid": "personal"}, {"uuid": "team"}]"#,
            if active { 1 } else { 2 },
        )
        .await;
        let personal = mock_response_expect(
            &mut server,
            "GET",
            "/organizations/personal/usage",
            200,
            personal_payload.as_str(),
            1,
        )
        .await;
        let team = mock_response_expect(
            &mut server,
            "GET",
            "/organizations/team/usage",
            200,
            r#"{"five_hour":{"utilization":28}}"#,
            if active { 0 } else { 1 },
        )
        .await;
        let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
        let result = fetcher
            .fetch_with_cookie_header_with_credits(
                "sessionKey=sk-ant-fixture-token",
                include_credits,
            )
            .await
            .unwrap();
        list.assert_async().await;
        personal.assert_async().await;
        team.assert_async().await;
        result
    }

    #[tokio::test]
    async fn active_duet_keeps_its_organization_and_is_hidden_when_optional_credits_off() {
        let shown = fetch_org_selection(true, true).await;
        assert_eq!(
            shown
                .display_details()
                .iter()
                .map(|row| row.title())
                .collect::<Vec<_>>(),
            vec!["Claude Duet credit"]
        );
        assert!(shown.usage.primary.is_informational);

        let hidden = fetch_org_selection(true, false).await;
        assert!(hidden.display_details().is_empty());
        assert!(hidden.usage.primary.is_informational);
    }

    #[tokio::test]
    async fn expired_duet_does_not_keep_an_empty_organization() {
        let result = fetch_org_selection(false, true).await;
        assert!(result.display_details().is_empty());
        assert_eq!(result.usage.primary.used_percent, 28.0);
    }
}
