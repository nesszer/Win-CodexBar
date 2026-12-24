//! Alibaba Cloud Model Studio – Coding Plan provider.
//!
//! Flow:
//! 1. Resolve cookies for the selected Alibaba region.
//! 2. Fetch a dashboard `SEC_TOKEN`, cached by region and cookie identity.
//! 3. POST to the console data gateway and parse the Coding Plan quota payload.

mod parser;
mod sec_token;

use async_trait::async_trait;

use crate::browser::cookies::{Cookie, CookieExtractor, CookieRequestScope};
use crate::browser::session_scan::{BrowserCookieStore, SystemCookieStore};
use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, SourceMode,
    UsageSnapshot,
};
use crate::provider_config::alibaba_region as region;
use crate::providers::{cookie_is_unexpired, first_browser_session, is_login_redirect};

use self::parser::parse_response;
pub use self::region::AlibabaRegion;
use self::sec_token::{
    cached_sec_token, extract_cookie_value, extract_sec_token, invalidate_sec_token,
    sec_token_cache_key, store_sec_token,
};

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/149.0.0.0 Safari/537.36";

/// Hosts the console redirects to when the browser session is signed out.
const LOGIN_HOSTS: &[&str] = &[
    "signin.aliyun.com",
    "account.aliyun.com",
    "passport.alibabacloud.com",
];

/// Cookie family a region's console session lives under: `aliyun.com` for
/// mainland China, `alibabacloud.com` everywhere else.
fn browser_scan_domain(region: AlibabaRegion) -> &'static str {
    if region.is_china() {
        "aliyun.com"
    } else {
        "alibabacloud.com"
    }
}

/// The cookie header for one browser profile, or `None` when the profile has
/// no signed-in console session for `region`. Only cookies the region's own
/// gateway host receives are kept, expired and empty values are dropped, and
/// the login ticket must be present with one of the login pk or id cookies.
fn region_session_header(cookies: &[Cookie], region: AlibabaRegion, now: i64) -> Option<String> {
    let scope = CookieRequestScope {
        scan_domain: browser_scan_domain(region),
        host: region.gateway().strip_prefix("https://")?,
    };
    let scoped: Vec<Cookie> = cookies
        .iter()
        .filter(|cookie| {
            !cookie.value.is_empty()
                && cookie_is_unexpired(cookie.expires, now)
                && scope.applies_to(&cookie.domain)
        })
        .cloned()
        .collect();
    let has = |name: &str| scoped.iter().any(|cookie| cookie.name == name);
    if !has("login_aliyunid_ticket")
        || !["login_aliyunid_pk", "login_current_pk", "login_aliyunid"]
            .iter()
            .any(|name| has(name))
    {
        return None;
    }
    Some(CookieExtractor::build_cookie_header(&scoped))
}

/// Browser cookie header for `region`, read through `store` one browser
/// profile at a time; the first profile with a signed-in session wins.
fn browser_cookie_header_for_region<S: BrowserCookieStore>(
    store: S,
    region: AlibabaRegion,
) -> Result<String, ProviderError> {
    let now = chrono::Utc::now().timestamp();
    first_browser_session(store, browser_scan_domain(region), |cookies| {
        region_session_header(cookies, region, now)
    })
}

#[derive(Default)]
pub struct AlibabaProvider;

impl AlibabaProvider {
    pub fn new() -> Self {
        Self
    }

    /// Resolve the [`AlibabaRegion`] from a settings value.
    pub fn region_from_settings(value: Option<&str>) -> AlibabaRegion {
        AlibabaRegion::from_settings_value(value)
    }

    /// Cookie domain for the browser import UI, driven by the selected region.
    pub fn cookie_domain_for_region(value: Option<&str>) -> &'static str {
        region::cookie_domain_for_region(value)
    }

    /// Dashboard URL for the selected region.
    pub fn dashboard_url_for_region(value: Option<&str>) -> String {
        Self::region_from_settings(value).dashboard_url()
    }

    fn resolve_cookies(&self, ctx: &FetchContext) -> Result<String, ProviderError> {
        if let Some(ref manual) = ctx.manual_cookie_header {
            let trimmed = manual.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }

        let region = AlibabaRegion::from_settings_value(ctx.api_region.as_deref());
        browser_cookie_header_for_region(SystemCookieStore, region)
    }

    async fn resolve_sec_token(
        &self,
        client: &reqwest::Client,
        cookies: &str,
        region: AlibabaRegion,
        cache_key: &str,
        force_fresh: bool,
    ) -> Option<String> {
        let cached = if force_fresh {
            None
        } else {
            cached_sec_token(cache_key)
        };
        if let Some(token) = cached {
            return Some(token);
        }

        let token = self.fetch_sec_token(client, cookies, region).await?;
        store_sec_token(cache_key, &token);
        Some(token)
    }

    async fn fetch_sec_token(
        &self,
        client: &reqwest::Client,
        cookies: &str,
        region: AlibabaRegion,
    ) -> Option<String> {
        let dashboard_url = format!("{}?tab=plan", region.dashboard_url());
        let resp = client
            .get(&dashboard_url)
            .header("Cookie", cookies)
            .header("User-Agent", USER_AGENT)
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            tracing::debug!(
                status = %resp.status(),
                region = ?region,
                "Alibaba dashboard fetch returned non-success; not falling back to cookie sec_token",
            );
            return None;
        }

        let html = resp.text().await.ok()?;
        extract_sec_token(&html).or_else(|| extract_cookie_value("sec_token", cookies))
    }

    async fn fetch_via_web(&self, ctx: &FetchContext) -> Result<UsageSnapshot, ProviderError> {
        let region = AlibabaRegion::from_settings_value(ctx.api_region.as_deref());
        let cookies = self.resolve_cookies(ctx)?;
        let cache_key = sec_token_cache_key(region.region_code(), &cookies);

        let client = crate::core::credentialed_http_client_builder()
            .timeout(std::time::Duration::from_secs(ctx.web_timeout.max(15)))
            .build()
            .map_err(|e| ProviderError::Other(e.to_string()))?;

        let mut force_fresh = false;
        let mut last_err = ProviderError::AuthRequired;
        for _attempt in 0..2 {
            let sec_token = self
                .resolve_sec_token(&client, &cookies, region, &cache_key, force_fresh)
                .await;
            match self
                .request_quota(&client, &cookies, region, sec_token)
                .await
            {
                Ok(usage) => return Ok(usage),
                Err(ProviderError::AuthRequired) => {
                    invalidate_sec_token(&cache_key);
                    force_fresh = true;
                    last_err = ProviderError::AuthRequired;
                }
                Err(e) => return Err(e),
            }
        }
        Err(last_err)
    }

    async fn request_quota(
        &self,
        client: &reqwest::Client,
        cookies: &str,
        region: AlibabaRegion,
        sec_token: Option<String>,
    ) -> Result<UsageSnapshot, ProviderError> {
        let profile = region.request_profile();
        let cna = extract_cookie_value("cna", cookies).unwrap_or_default();
        let referer = format!("{}?tab=plan", region.dashboard_url());
        let fe_url = format!("{referer}#/efm/subscription/coding-plan");

        let params = serde_json::json!({
            "Api": profile.api_method,
            "V": "1.0",
            "Data": {
                "queryCodingPlanInstanceInfoRequest": {
                    "commodityCode": profile.commodity_code,
                    "onlyLatestOne": true
                },
                "cornerstoneParam": {
                    "feTraceId": uuid::Uuid::new_v4().to_string(),
                    "feURL": fe_url,
                    "protocol": "V2",
                    "console": "ONE_CONSOLE",
                    "productCode": "p_efm",
                    "switchAgent": profile.switch_agent,
                    "switchUserType": profile.switch_user_type,
                    "domain": profile.console_domain,
                    "consoleSite": profile.console_site,
                    "userNickName": "",
                    "userPrincipalName": "",
                    "xsp_lang": "en-US",
                    "X-Anonymous-Id": cna
                }
            }
        });

        let url = format!(
            "{}/data/api.json?action={}&product={}&_tag=",
            profile.gateway, profile.api_action, profile.api_product
        );

        let mut form = vec![
            ("action", profile.api_action.to_string()),
            ("product", profile.api_product.to_string()),
            ("api", profile.api_method.to_string()),
            ("_v", "undefined".to_string()),
            ("params", params.to_string()),
            ("region", region.region_code().to_string()),
        ];
        if let Some(token) = sec_token.filter(|t| !t.is_empty()) {
            form.push(("sec_token", token));
        }

        let resp = client
            .post(&url)
            .header("Cookie", cookies)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "*/*")
            .header("Origin", profile.gateway)
            .header("Referer", &referer)
            .header("User-Agent", USER_AGENT)
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .form(&form)
            .send()
            .await?;

        if is_login_redirect(&resp, LOGIN_HOSTS) {
            return Err(ProviderError::AuthRequired);
        }
        let status = resp.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(ProviderError::AuthRequired);
        }
        if !status.is_success() {
            return Err(ProviderError::Other(format!("HTTP {status}")));
        }

        let body = resp.bytes().await?;
        let first_nonws = body.iter().find(|&&b| !b.is_ascii_whitespace()).copied();
        if first_nonws == Some(b'<') {
            return Err(ProviderError::AuthRequired);
        }

        let json: serde_json::Value =
            serde_json::from_slice(&body).map_err(|e| ProviderError::Parse(e.to_string()))?;
        parse_response(&json)
    }
}

#[async_trait]
impl Provider for AlibabaProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Alibaba
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!(region = ?ctx.api_region, "Fetching Alibaba Coding Plan usage");
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => {
                let usage = self.fetch_via_web(ctx).await?;
                Ok(ProviderFetchResult::new(usage, "web"))
            }
            SourceMode::Cli => Err(ProviderError::UnsupportedSource(SourceMode::Cli)),
            SourceMode::OAuth => Err(ProviderError::UnsupportedSource(SourceMode::OAuth)),
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }

    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_domain_for_region_mapping() {
        assert_eq!(
            AlibabaProvider::cookie_domain_for_region(None),
            "modelstudio.console.alibabacloud.com"
        );
        // Upstream 0.88.1 (#5513) moved China to bailian.console.aliyun.com,
        // which contradicts the previous bailian.console.alibabacloud.com value.
        assert_eq!(
            AlibabaProvider::cookie_domain_for_region(Some("cn")),
            "bailian.console.aliyun.com"
        );
    }

    #[test]
    fn owns_browser_cookie_resolution_is_true() {
        assert!(AlibabaProvider::new().owns_browser_cookie_resolution());
    }

    use crate::browser::detection::BrowserType;
    use crate::browser::session_scan::test_support::FakeCookieStore;

    fn resolve(store: &FakeCookieStore, region: AlibabaRegion) -> Result<String, ProviderError> {
        browser_cookie_header_for_region(store, region)
    }

    #[test]
    fn china_session_accepts_only_the_aliyun_family() {
        let store = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "aliyun.com",
            &[
                (".aliyun.com", "login_aliyunid_ticket", "synthetic-ticket"),
                (".aliyun.com", "login_current_pk", "synthetic-pk"),
            ],
        );
        let header = resolve(&store, AlibabaRegion::ChinaMainland).expect("china session");
        assert!(header.contains("login_aliyunid_ticket=synthetic-ticket"));
        assert!(header.contains("login_current_pk=synthetic-pk"));
    }

    #[test]
    fn international_session_accepts_only_the_alibabacloud_family() {
        let store = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "alibabacloud.com",
            &[
                (".alibabacloud.com", "login_aliyunid_ticket", "intl-ticket"),
                (".alibabacloud.com", "login_aliyunid", "intl-id"),
            ],
        );
        let header = resolve(&store, AlibabaRegion::Singapore).expect("intl session");
        assert!(header.contains("login_aliyunid_ticket=intl-ticket"));

        // The China region never reads the international cookie family.
        assert!(matches!(
            resolve(&store, AlibabaRegion::ChinaMainland),
            Err(ProviderError::NoCookies)
        ));
        let china = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "aliyun.com",
            &[
                (".aliyun.com", "login_aliyunid_ticket", "cn-ticket"),
                (".aliyun.com", "login_aliyunid", "cn-id"),
            ],
        );
        assert!(matches!(
            resolve(&china, AlibabaRegion::Singapore),
            Err(ProviderError::NoCookies)
        ));
    }

    #[test]
    fn lookalike_domains_are_rejected() {
        let store = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "aliyun.com",
            &[
                (".evilaliyun.com", "login_aliyunid_ticket", "evil-ticket"),
                (".evilaliyun.com", "login_aliyunid_pk", "evil-pk"),
                (
                    "aliyun.com.example",
                    "login_aliyunid_ticket",
                    "lookalike-ticket",
                ),
                ("aliyun.com.example", "login_aliyunid_pk", "lookalike-pk"),
            ],
        );
        assert!(matches!(
            resolve(&store, AlibabaRegion::ChinaMainland),
            Err(ProviderError::NoCookies)
        ));

        let intl = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "alibabacloud.com",
            &[
                (
                    ".notalibabacloud.com",
                    "login_aliyunid_ticket",
                    "not-ticket",
                ),
                (".notalibabacloud.com", "login_aliyunid", "not-id"),
            ],
        );
        assert!(matches!(
            resolve(&intl, AlibabaRegion::Singapore),
            Err(ProviderError::NoCookies)
        ));
    }

    #[test]
    fn session_without_login_ticket_is_rejected() {
        let store = FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "aliyun.com",
            &[
                (".aliyun.com", "login_current_pk", "synthetic-pk"),
                (".aliyun.com", "login_aliyunid", "synthetic-id"),
            ],
        );
        assert!(matches!(
            resolve(&store, AlibabaRegion::ChinaMainland),
            Err(ProviderError::NoCookies)
        ));
    }
}
