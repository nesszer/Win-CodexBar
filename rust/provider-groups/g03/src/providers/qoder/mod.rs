//! Qoder provider implementation.
//!
//! Uses browser/manual cookies against the international (`qoder.com`) or
//! China (`qoder.com.cn`) usage API. Every cookie is bound to the origin it
//! belongs to; see `routing`.

mod org;
mod routing;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::Client;
use reqwest::header::HeaderValue;
use serde_json::Value;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, RateWindow, SourceMode,
    UsageSnapshot,
};
use crate::providers::{normalize_cookie_pairs, strip_cookie_prefix};

const BX_VERSION: &str = "2.5.35";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Upstream organization lookups stop starting new requests after this budget.
const ORGANIZATION_BUDGET: Duration = Duration::from_secs(16);
/// Each optional organization GET waits at most this long (min of the request timeout and 3 s).
const OPTIONAL_REQUEST_TIMEOUT: Duration = if REQUEST_TIMEOUT.as_secs() < 3 {
    REQUEST_TIMEOUT
} else {
    Duration::from_secs(3)
};
const ORGANIZATION_UNIT: &str = "credits";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

use org::{enterprise_snapshot, parse_organization, plan_refresh};
use routing::QoderSite;

pub struct QoderProvider {
    client: Client,
}

impl QoderProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .unwrap_or_else(|_| Client::new()),
        }
    }

    async fn fetch_usage_web(
        &self,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        if let Some(raw) = ctx.manual_cookie_header.as_deref() {
            // An invalid or unroutable capture never becomes a request.
            let credential = routing::manual_credential(raw).ok_or(ProviderError::NoCookies)?;
            let candidate = Candidate {
                site: credential.site,
                cookie_header: credential.cookie_header,
                source: format!("manual / {}", credential.site.domain()),
            };
            // A manual credential is terminal: a rejection or failure is the
            // answer, never a reason to try another site or a browser.
            return self.fetch_candidate(&candidate).await;
        }
        self.fetch_browser_candidates().await
    }

    /// Try every browser session for the international site, then the China
    /// site. Each session is sent only to the origin it was read for.
    async fn fetch_browser_candidates(&self) -> Result<ProviderFetchResult, ProviderError> {
        let mut tally = AttemptTally::default();
        for site in QoderSite::ALL {
            let candidates =
                match crate::providers::browser_cookie_headers_for_domain(site.domain()) {
                    Ok(headers) => browser_candidates(site, headers),
                    Err(ProviderError::NoCookies) => continue,
                    Err(error) => {
                        tally.record_import_error(error);
                        continue;
                    }
                };
            for candidate in &candidates {
                match self.fetch_candidate(candidate).await {
                    Ok(result) => return Ok(result),
                    Err(error) => tally.record(error),
                }
            }
        }
        Err(tally.into_error())
    }

    async fn fetch_candidate(
        &self,
        candidate: &Candidate,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let started = Instant::now();
        let request = build_request(&self.client, candidate)?;
        let response = self.client.execute(request).await?;
        let status = response.status().as_u16();
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let final_url = response.url().as_str().to_owned();
        check_response(status, location.as_deref(), &final_url, candidate.site)?;
        let value = response
            .json::<Value>()
            .await
            .map_err(|e| ProviderError::Parse(format!("Failed to parse Qoder usage: {e}")))?;
        let member = snapshot_from_payload(&value, &candidate.source)?;
        let snapshot = self
            .with_organization_lookup(candidate, &value, member, started)
            .await;
        Ok(ProviderFetchResult::new(snapshot, "web"))
    }

    /// Upstream organization lookup. A positive member total is returned as is.
    /// Otherwise the usage response may name an organization package; an
    /// enterprise member also reads its shared quota and plan refresh date.
    async fn with_organization_lookup(
        &self,
        candidate: &Candidate,
        value: &Value,
        member: UsageSnapshot,
        started: Instant,
    ) -> UsageSnapshot {
        if !organization_lookup_needed(value.get("data").unwrap_or(value)) {
            return member;
        }
        let Some(usage_body) = self
            .optional_json(candidate, "/sash/api/v2/me/usage", started)
            .await
        else {
            return member;
        };
        let usage = usage_body.get("data").unwrap_or(&usage_body);
        if usage.get("displayMode").and_then(Value::as_str) != Some("enterprise") {
            return match parse_organization(usage, &member, ORGANIZATION_UNIT) {
                Some(org) => labeled(org),
                None => member,
            };
        }
        let Some(shared_body) = self
            .optional_json(
                candidate,
                "/api/v1/me/organization-shared-usages/big_model_credits",
                started,
            )
            .await
        else {
            return member;
        };
        let shared = shared_body.get("data").unwrap_or(&shared_body);
        let Some(org) = enterprise_snapshot(shared, &member, ORGANIZATION_UNIT) else {
            return member;
        };
        let mut snapshot = labeled(org);
        if let Some(plan_body) = self
            .optional_json(candidate, "/api/v1/me/userplan", started)
            .await
        {
            let plan = plan_body.get("data").unwrap_or(&plan_body);
            if let Some(refresh) = plan_refresh(plan) {
                snapshot.primary.resets_at = Some(refresh);
            }
        }
        snapshot
    }

    /// Upstream `optionalJSON`: one GET on the candidate's origin with the same
    /// headers. Skipped once the fetch is past its 16 s budget. Transport,
    /// non-2xx and JSON failures all yield `None`, which keeps the snapshot.
    async fn optional_json(
        &self,
        candidate: &Candidate,
        path: &str,
        started: Instant,
    ) -> Option<Value> {
        if started.elapsed() > ORGANIZATION_BUDGET {
            return None;
        }
        let url = format!("{}{path}", candidate.site.origin());
        let mut request = request_to(&self.client, candidate, &url).ok()?;
        *request.timeout_mut() = Some(OPTIONAL_REQUEST_TIMEOUT);
        let response = self.client.execute(request).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        response.json::<Value>().await.ok()
    }
}

/// One credential bound to the single site it may be sent to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Candidate {
    site: QoderSite,
    cookie_header: String,
    /// Shown as the login method: `<browser> / <domain>` or `manual / <domain>`.
    source: String,
}

fn browser_candidates(site: QoderSite, headers: Vec<(String, String)>) -> Vec<Candidate> {
    headers
        .into_iter()
        .filter_map(|(browser, header)| {
            Some(Candidate {
                site,
                cookie_header: normalize_cookie_header(&header)?,
                source: format!("{browser} / {}", site.domain()),
            })
        })
        .collect()
}

fn build_request(
    client: &Client,
    candidate: &Candidate,
) -> Result<reqwest::Request, ProviderError> {
    request_to(client, candidate, &candidate.site.usage_url())
}

fn request_to(
    client: &Client,
    candidate: &Candidate,
    url: &str,
) -> Result<reqwest::Request, ProviderError> {
    let origin = candidate.site.origin();
    let mut cookie =
        HeaderValue::from_str(&candidate.cookie_header).map_err(|_| ProviderError::NoCookies)?;
    cookie.set_sensitive(true);
    Ok(client
        .get(url)
        .header("Cookie", cookie)
        .header("Accept", "application/json, text/plain, */*")
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("User-Agent", USER_AGENT)
        .header("Origin", origin)
        .header("Referer", candidate.site.referer())
        .header("X-Requested-With", "XMLHttpRequest")
        .header("Bx-V", BX_VERSION)
        .build()?)
}

/// Classify a Qoder response. A 401/403 or a redirect (or followed final URL)
/// to the selected site's sign-in page means the session was rejected. Other
/// non-2xx responses keep their HTTP error; 2xx responses are accepted.
fn check_response(
    status: u16,
    location: Option<&str>,
    final_url: &str,
    site: QoderSite,
) -> Result<(), ProviderError> {
    if status == 401 || status == 403 {
        return Err(ProviderError::AuthRequired);
    }
    let sign_in_url = match status {
        301 | 302 | 303 | 307 | 308 => location,
        200 => Some(final_url),
        _ => None,
    };
    if sign_in_url.is_some_and(|url| is_sign_in_url(url, site)) {
        return Err(ProviderError::AuthRequired);
    }
    if !(200..300).contains(&status) {
        return Err(ProviderError::Other(format!(
            "Qoder API returned HTTP {status}."
        )));
    }
    Ok(())
}

/// Matches an HTTPS (or scheme-relative) login/signin URL and captures its
/// regional domain when one is named.
fn is_sign_in_url(url: &str, site: QoderSite) -> bool {
    static PATTERN: OnceLock<regex_lite::Regex> = OnceLock::new();
    let pattern = PATTERN.get_or_init(|| {
        regex_lite::Regex::new(
            r"(?i)^(?:(?:https:)?//(?:www\.)?(qoder\.com(?:\.cn)?)(?::443)?)?/(?:login|signin)(?:[/?#]|$)",
        )
        .expect("valid Qoder sign-in URL pattern")
    });
    let Some(captures) = pattern.captures(url) else {
        return false;
    };
    match captures.get(1) {
        Some(domain) => domain.as_str().to_ascii_lowercase() == site.domain(),
        None => true,
    }
}

/// Upstream `planTotal > 0`: a positive base-plus-shared member total means no
/// organization request. A response without a totalQuota summary never looks
/// up an organization, and an unreadable summary keeps the member snapshot.
fn organization_lookup_needed(root: &Value) -> bool {
    matches!(
        quota_summary(root, &["totalQuota", "total_quota"]),
        Ok(Some(_))
    ) && member_quota_total(root).is_ok_and(|total| total <= 0.0)
}

fn member_quota_total(root: &Value) -> Result<f64, ProviderError> {
    let mut total = 0.0;
    for keys in [
        &["totalQuota", "total_quota"][..],
        &["sharedQuota", "shared_quota"][..],
    ] {
        if let Some(summary) = quota_summary(root, keys)? {
            total += summary.total;
        }
    }
    Ok(total)
}

/// Organization snapshots carry the member's credits and the shared balance.
fn labeled(snapshot: UsageSnapshot) -> UsageSnapshot {
    snapshot
        .with_primary_label("Credits")
        .with_secondary_label("Shared credits")
}

/// Outcome bookkeeping across candidates. A rejection (401/403) moves on to
/// the next candidate; any other failure is remembered but does not stop the
/// search either, and outranks a rejection when nothing succeeds.
#[derive(Default)]
struct AttemptTally {
    rejected: bool,
    failure: Option<ProviderError>,
    import_error: Option<ProviderError>,
}

impl AttemptTally {
    fn record(&mut self, error: ProviderError) {
        match error {
            ProviderError::AuthRequired => self.rejected = true,
            other => self.failure = Some(other),
        }
    }

    fn record_import_error(&mut self, error: ProviderError) {
        self.import_error.get_or_insert(error);
    }

    fn into_error(self) -> ProviderError {
        if let Some(failure) = self.failure {
            failure
        } else if self.rejected {
            ProviderError::AuthRequired
        } else {
            self.import_error.unwrap_or(ProviderError::NoCookies)
        }
    }
}

impl Default for QoderProvider {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_cookie_header(raw: &str) -> Option<String> {
    let header = raw.trim();
    if header.chars().any(char::is_control) {
        return None;
    }
    normalize_cookie_pairs(strip_cookie_prefix(header))
}

fn snapshot_from_payload(
    value: &Value,
    login_method: &str,
) -> Result<UsageSnapshot, ProviderError> {
    let root = value.get("data").unwrap_or(value);
    if let Some(snapshot) = quota_summary_snapshot(root, login_method)? {
        return Ok(snapshot);
    }

    let windows = collect_credit_windows(root);
    let primary = windows
        .first()
        .cloned()
        .ok_or_else(|| ProviderError::Parse("Missing Qoder credit usage".into()))?;
    let mut snapshot = UsageSnapshot::new(primary).with_login_method(login_method);
    if let Some(shared) = windows.get(1).cloned() {
        snapshot = snapshot.with_secondary(shared);
    }
    for (idx, window) in windows.into_iter().skip(2).enumerate() {
        snapshot =
            snapshot.with_extra_rate_window(format!("qoder-{idx}"), "Additional credits", window);
    }
    Ok(snapshot)
}

#[derive(Debug, Clone, Copy)]
struct QoderQuotaSummary {
    used: f64,
    total: f64,
    remaining: f64,
    percentage: f64,
    unit: Option<&'static str>,
}

fn quota_summary_snapshot(
    root: &Value,
    login_method: &str,
) -> Result<Option<UsageSnapshot>, ProviderError> {
    let Some(base) = quota_summary(root, &["totalQuota", "total_quota"])? else {
        return Ok(None);
    };
    let shared = quota_summary(root, &["sharedQuota", "shared_quota"])?;
    let merged = if let Some(shared) = shared {
        merge_quota_summaries(base, shared)?
    } else {
        base
    };
    let reset = ["nextResetAt", "next_reset_at"]
        .iter()
        .find_map(|key| string_from_value_keys(root, &[*key]).and_then(parse_datetime));
    let description = Some(format!(
        "{:.0}/{:.0} {} used, {:.0} remaining",
        merged.used,
        merged.total,
        merged.unit.unwrap_or("credits"),
        merged.remaining
    ));
    Ok(Some(
        UsageSnapshot::new(RateWindow::with_details(
            merged.percentage,
            None,
            reset,
            description,
        ))
        .with_login_method(login_method),
    ))
}

fn quota_summary(
    root: &Value,
    container_keys: &[&str],
) -> Result<Option<QoderQuotaSummary>, ProviderError> {
    let Some(container) = container_keys.iter().find_map(|key| root.get(*key)) else {
        return Ok(None);
    };
    let Some(summary) = container
        .get("quotaSummary")
        .or_else(|| container.get("quota_summary"))
    else {
        return Ok(None);
    };

    let used = number_from_value_keys(summary, &["usedValue", "used_value"])
        .ok_or_else(|| ProviderError::Parse("Missing Qoder usedValue".into()))?;
    let total = number_from_value_keys(summary, &["limitValue", "limit_value"])
        .ok_or_else(|| ProviderError::Parse("Missing Qoder limitValue".into()))?;
    let remaining = number_from_value_keys(summary, &["remainingValue", "remaining_value"])
        .unwrap_or_else(|| (total - used).max(0.0));
    let provided = number_from_value_keys(summary, &["usagePercentage", "usage_percentage"]);
    let percentage = usage_percentage(used, total, remaining, provided)?;
    let unit = string_from_value_keys(summary, &["unit"]).map(|unit| {
        if unit.eq_ignore_ascii_case("credit") || unit.eq_ignore_ascii_case("credits") {
            "credits"
        } else {
            "units"
        }
    });

    Ok(Some(QoderQuotaSummary {
        used,
        total,
        remaining,
        percentage,
        unit,
    }))
}

fn merge_quota_summaries(
    base: QoderQuotaSummary,
    shared: QoderQuotaSummary,
) -> Result<QoderQuotaSummary, ProviderError> {
    let used = base.used + shared.used;
    let total = base.total + shared.total;
    let remaining = base.remaining + shared.remaining;
    Ok(QoderQuotaSummary {
        used,
        total,
        remaining,
        percentage: usage_percentage(used, total, remaining, None)?,
        unit: base.unit.or(shared.unit),
    })
}

fn usage_percentage(
    used: f64,
    total: f64,
    remaining: f64,
    provided: Option<f64>,
) -> Result<f64, ProviderError> {
    if used < 0.0 || total < 0.0 || remaining < 0.0 {
        return Err(ProviderError::Parse(
            "Qoder quota values must be nonnegative".into(),
        ));
    }
    if total == 0.0 {
        if used != 0.0 || remaining != 0.0 {
            return Err(ProviderError::Parse(
                "Qoder zero total quota has nonzero usage".into(),
            ));
        }
        return Ok(provided.unwrap_or(100.0));
    }
    Ok(provided.unwrap_or(used / total * 100.0))
}

fn number_from_value_keys(value: &Value, keys: &[&str]) -> Option<f64> {
    let map = value.as_object()?;
    number_from_keys(map, keys)
}

fn string_from_value_keys(value: &Value, keys: &[&str]) -> Option<String> {
    let map = value.as_object()?;
    string_from_keys(map, keys)
}

fn collect_credit_windows(value: &Value) -> Vec<RateWindow> {
    let mut out = Vec::new();
    collect_credit_windows_inner(value, &mut out);
    out.sort_by(|a, b| b.used_percent.total_cmp(&a.used_percent));
    out
}

fn collect_credit_windows_inner(value: &Value, out: &mut Vec<RateWindow>) {
    match value {
        Value::Object(map) => {
            if let Some(window) = rate_window_from_object(map) {
                out.push(window);
            }
            for value in map.values() {
                collect_credit_windows_inner(value, out);
            }
        }
        Value::Array(items) => {
            for value in items {
                collect_credit_windows_inner(value, out);
            }
        }
        _ => {}
    }
}

fn rate_window_from_object(map: &serde_json::Map<String, Value>) -> Option<RateWindow> {
    let used = number_from_keys(
        map,
        &[
            "used",
            "usedCredits",
            "used_credits",
            "usage",
            "usedQuota",
            "used_quota",
        ],
    );
    let total = number_from_keys(
        map,
        &[
            "total",
            "totalCredits",
            "total_credits",
            "limit",
            "quota",
            "quotaLimit",
            "quota_limit",
        ],
    );
    let percent = number_from_keys(
        map,
        &[
            "usedPercent",
            "used_percent",
            "usagePercent",
            "usage_percent",
            "percent",
        ],
    )
    .or_else(|| match (used, total) {
        (Some(used), Some(total)) if total > 0.0 => Some(used / total * 100.0),
        _ => None,
    })?;
    let reset = ["nextResetAt", "next_reset_at", "resetAt", "reset_at"]
        .iter()
        .find_map(|key| string_from_keys(map, &[*key]).and_then(parse_datetime));
    let description = match (used, total) {
        (Some(used), Some(total)) => Some(format!("{used:.0}/{total:.0} credits")),
        (Some(used), None) => Some(format!("{used:.0} credits used")),
        _ => None,
    };
    Some(RateWindow::with_details(
        normalized_percent(percent),
        None,
        reset,
        description,
    ))
}

fn number_from_keys(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| match map.get(*key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    })
}

fn string_from_keys(map: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| match map.get(*key)? {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn normalized_percent(value: f64) -> f64 {
    if value <= 1.0 { value * 100.0 } else { value }
}

fn parse_datetime(raw: String) -> Option<DateTime<Utc>> {
    if let Ok(number) = raw.parse::<f64>() {
        // Zero and negative timestamps are placeholders, not dates; treat them as missing.
        if !number.is_finite() || number <= 0.0 {
            return None;
        }
        let seconds = if number > 10_000_000_000.0 {
            number / 1000.0
        } else {
            number
        };
        // Epoch seconds (or ms normalized above); real dates are far below i64::MAX.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "normalized epoch seconds fit i64"
        )]
        let secs = seconds as i64;
        return DateTime::<Utc>::from_timestamp(secs, 0);
    }
    DateTime::parse_from_rfc3339(&raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

#[async_trait]
impl Provider for QoderProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Qoder
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => self.fetch_usage_web(ctx).await,
            SourceMode::OAuth | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }

    fn automatic_prefers_window_with_room(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_qoder_credit_payload() {
        let payload = serde_json::json!({
            "data": {
                "totalCredits": 1000,
                "usedCredits": 125,
                "nextResetAt": "2026-07-03T00:00:00Z"
            }
        });
        let snapshot = snapshot_from_payload(&payload, "Qoder").unwrap();
        assert_eq!(snapshot.primary.used_percent, 12.5);
        assert!(snapshot.primary.resets_at.is_some());
    }

    #[test]
    fn parses_qoder_quota_summary_payload() {
        let payload = serde_json::json!({
            "totalQuota": {
                "quotaSummary": {
                    "usedValue": 50,
                    "limitValue": 200,
                    "remainingValue": 150,
                    "unit": "credits"
                }
            },
            "sharedQuota": {
                "quota_summary": {
                    "used_value": 25,
                    "limit_value": 100,
                    "remaining_value": 75,
                    "usage_percentage": 25
                }
            },
            "nextResetAt": 1783036800000_i64
        });
        let snapshot = snapshot_from_payload(&payload, "Qoder").unwrap();
        assert_eq!(snapshot.primary.used_percent, 25.0);
        assert_eq!(
            snapshot.primary.reset_description.as_deref(),
            Some("75/300 credits used, 225 remaining")
        );
        assert!(snapshot.primary.resets_at.is_some());
    }

    #[test]
    fn qoder_non_positive_reset_timestamps_are_ignored() {
        for raw in [0_i64, -1] {
            let payload = serde_json::json!({
                "totalQuota": {
                    "quotaSummary": {
                        "usedValue": 50,
                        "limitValue": 200,
                        "remainingValue": 150,
                        "unit": "credits"
                    }
                },
                "nextResetAt": raw
            });
            let snapshot = snapshot_from_payload(&payload, "Qoder").unwrap();
            assert!(snapshot.primary.resets_at.is_none());
        }
    }

    #[test]
    fn qoder_zero_quota_summary_reset_falls_back_to_next_reset_at() {
        let payload = serde_json::json!({
            "totalQuota": {
                "quotaSummary": {
                    "usedValue": 50,
                    "limitValue": 200,
                    "remainingValue": 150,
                    "unit": "credits"
                }
            },
            "nextResetAt": 0,
            "next_reset_at": 1783036800000_i64
        });
        let snapshot = snapshot_from_payload(&payload, "Qoder").unwrap();
        assert!(snapshot.primary.resets_at.is_some());
    }

    #[test]
    fn qoder_credit_window_non_positive_reset_is_ignored_then_falls_back() {
        let zero_only = serde_json::json!({
            "data": {
                "totalCredits": 1000,
                "usedCredits": 125,
                "nextResetAt": 0
            }
        });
        let snapshot = snapshot_from_payload(&zero_only, "Qoder").unwrap();
        assert!(snapshot.primary.resets_at.is_none());

        let with_fallback = serde_json::json!({
            "data": {
                "totalCredits": 1000,
                "usedCredits": 125,
                "nextResetAt": 0,
                "next_reset_at": 1783036800000_i64
            }
        });
        let snapshot = snapshot_from_payload(&with_fallback, "Qoder").unwrap();
        assert!(snapshot.primary.resets_at.is_some());
    }

    #[test]
    fn qoder_zero_total_quota_defaults_to_exhausted() {
        let payload = serde_json::json!({
            "totalQuota": {
                "quotaSummary": {
                    "usedValue": 0,
                    "limitValue": 0,
                    "remainingValue": 0
                }
            }
        });
        let snapshot = snapshot_from_payload(&payload, "Qoder").unwrap();
        assert_eq!(snapshot.primary.used_percent, 100.0);
    }

    #[test]
    fn normalizes_cookie_header() {
        assert_eq!(
            normalize_cookie_header("Cookie: a=1; empty=; b=2").as_deref(),
            Some("a=1; b=2")
        );
    }

    #[test]
    fn normalize_cookie_header_rejects_control_characters() {
        assert_eq!(
            normalize_cookie_header(
                "a=1
Host: qoder.com.cn"
            ),
            None
        );
    }

    #[test]
    fn browser_candidates_bind_each_header_to_its_site_and_label() {
        let candidates = browser_candidates(
            QoderSite::China,
            vec![
                ("Chrome".to_string(), "Cookie: session=one".to_string()),
                ("Edge".to_string(), "empty=".to_string()),
                ("Brave".to_string(), "session=two".to_string()),
            ],
        );
        assert_eq!(
            candidates,
            vec![
                Candidate {
                    site: QoderSite::China,
                    cookie_header: "session=one".to_string(),
                    source: "Chrome / qoder.com.cn".to_string(),
                },
                Candidate {
                    site: QoderSite::China,
                    cookie_header: "session=two".to_string(),
                    source: "Brave / qoder.com.cn".to_string(),
                },
            ]
        );
    }

    #[test]
    fn request_carries_upstream_headers_for_the_candidate_origin_only() {
        for (site, origin) in [
            (QoderSite::International, "https://qoder.com"),
            (QoderSite::China, "https://qoder.com.cn"),
        ] {
            let candidate = Candidate {
                site,
                cookie_header: "session=fixture".to_string(),
                source: format!("manual / {}", site.domain()),
            };
            let request = build_request(&Client::new(), &candidate).unwrap();
            let header = |name: &str| request.headers().get(name).unwrap().to_str().unwrap();
            assert_eq!(
                request.url().as_str(),
                format!("{origin}/api/v2/me/usages/big_model_credits")
            );
            assert_eq!(header("Cookie"), "session=fixture");
            assert_eq!(header("Origin"), origin);
            assert_eq!(header("Referer"), format!("{origin}/account/usage"));
            assert_eq!(header("Bx-V"), "2.5.35");
            assert_eq!(header("X-Requested-With"), "XMLHttpRequest");
            assert_eq!(header("Accept-Language"), "en-US,en;q=0.9");
            assert!(request.headers().get("Cookie").unwrap().is_sensitive());
        }
    }

    #[test]
    fn positive_member_total_makes_no_organization_lookup() {
        let member = serde_json::json!({
            "totalQuota": {"quotaSummary": {"usedValue": 125, "limitValue": 1000}},
            "sharedQuota": {"quotaSummary": {"usedValue": 0, "limitValue": 200}}
        });
        assert!(!organization_lookup_needed(&member));
        let empty = serde_json::json!({
            "totalQuota": {"quotaSummary": {"usedValue": 0, "limitValue": 0}}
        });
        assert!(organization_lookup_needed(&empty));
        assert!(!organization_lookup_needed(
            &serde_json::json!({"totalCredits": 1000, "usedCredits": 125})
        ));
    }

    #[test]
    fn tally_without_attempts_reports_missing_credential() {
        assert!(matches!(
            AttemptTally::default().into_error(),
            ProviderError::NoCookies
        ));
    }

    #[test]
    fn check_response_treats_regional_sign_in_redirects_as_rejected_sessions() {
        for (status, location, sign_in) in [
            (302, "https://www.qoder.com/login", true),
            (302, "//www.qoder.com/login", true),
            (302, "//qoder.com.cn/login", false),
            (302, "/login?next=usage", true),
            (200, "https://qoder.com/signin", true),
            (302, "https://qoder.com/maintenance", false),
            (302, "https://qoder.com.invalid/login", false),
            (302, "https://qoder.com.cn/login", false),
            (302, "http://qoder.com/login", false),
            (304, "/login", false),
        ] {
            let final_url = if status == 200 {
                location
            } else {
                "https://qoder.com/api/v2/me/usages/big_model_credits"
            };
            let result =
                check_response(status, Some(location), final_url, QoderSite::International);
            if sign_in {
                assert!(
                    matches!(result, Err(ProviderError::AuthRequired)),
                    "{status} {location} should reject the session"
                );
            } else {
                let expected = format!("Qoder API returned HTTP {status}.");
                assert!(
                    matches!(result, Err(ProviderError::Other(message)) if message == expected),
                    "{status} {location} should keep its HTTP error"
                );
            }
        }

        for (status, location, sign_in) in [
            (302, "https://www.qoder.com.cn/login", true),
            (302, "https://qoder.com/login", false),
        ] {
            let final_url = "https://qoder.com.cn/api/v2/me/usages/big_model_credits";
            let result = check_response(status, Some(location), final_url, QoderSite::China);
            if sign_in {
                assert!(
                    matches!(result, Err(ProviderError::AuthRequired)),
                    "{status} {location} should reject the China session"
                );
            } else {
                let expected = format!("Qoder API returned HTTP {status}.");
                assert!(
                    matches!(result, Err(ProviderError::Other(message)) if message == expected),
                    "{status} {location} should keep its HTTP error"
                );
            }
        }

        let redirect = check_response(
            302,
            Some("https://qoder.com/login"),
            "https://qoder.com/api/v2/me/usages/big_model_credits",
            QoderSite::International,
        );
        let mut tally = AttemptTally::default();
        tally.record(redirect.expect_err("sign-in redirect is rejected"));
        assert!(matches!(tally.into_error(), ProviderError::AuthRequired));
    }

    #[test]
    fn tally_reports_expired_auth_when_every_candidate_was_rejected() {
        let mut tally = AttemptTally::default();
        tally.record(ProviderError::AuthRequired);
        tally.record(ProviderError::AuthRequired);
        assert!(matches!(tally.into_error(), ProviderError::AuthRequired));
    }

    #[test]
    fn tally_keeps_last_non_auth_failure_over_rejections() {
        for order in [[500, 0], [0, 503]] {
            let mut tally = AttemptTally::default();
            for status in order {
                tally.record(if status == 0 {
                    ProviderError::AuthRequired
                } else {
                    ProviderError::Other(format!("Qoder API returned HTTP {status}."))
                });
            }
            let ProviderError::Other(message) = tally.into_error() else {
                panic!("expected the non-auth failure");
            };
            assert!(message.contains("HTTP 50") || message.contains("HTTP 503"));
        }

        let mut tally = AttemptTally::default();
        tally.record(ProviderError::Other("first".into()));
        tally.record(ProviderError::Other("last".into()));
        assert!(matches!(tally.into_error(), ProviderError::Other(m) if m == "last"));
    }

    #[test]
    fn tally_reports_import_error_only_when_nothing_else_happened() {
        let mut tally = AttemptTally::default();
        tally.record_import_error(ProviderError::Other("locked".into()));
        assert!(matches!(tally.into_error(), ProviderError::Other(m) if m == "locked"));

        let mut tally = AttemptTally::default();
        tally.record_import_error(ProviderError::Other("locked".into()));
        tally.record(ProviderError::AuthRequired);
        assert!(matches!(tally.into_error(), ProviderError::AuthRequired));
    }
}
