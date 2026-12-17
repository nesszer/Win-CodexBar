//! MiniMax API region values read by core, the provider and settings.

/// MiniMax API region
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiniMaxRegion {
    Global,
    ChinaMainland,
}

impl MiniMaxRegion {
    pub fn from_settings_value(value: Option<&str>) -> Self {
        match value.unwrap_or_default().trim().to_lowercase().as_str() {
            "cn" | "china" | "china-mainland" | "china_mainland" | "mainland" => {
                Self::ChinaMainland
            }
            _ => Self::Global,
        }
    }

    pub fn settings_value(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::ChinaMainland => "cn",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Global => "Global (platform.minimax.io)",
            Self::ChinaMainland => "China mainland (platform.minimaxi.com)",
        }
    }

    pub fn base_url(self) -> &'static str {
        match self {
            Self::Global => "https://platform.minimax.io",
            Self::ChinaMainland => "https://platform.minimaxi.com",
        }
    }

    pub fn api_base_url(self) -> &'static str {
        match self {
            Self::Global => "https://api.minimax.io",
            Self::ChinaMainland => "https://api.minimaxi.com",
        }
    }

    pub fn cookie_domain(self) -> &'static str {
        match self {
            Self::Global => "platform.minimax.io",
            Self::ChinaMainland => "platform.minimaxi.com",
        }
    }

    /// WWW host for the remains-API fallback (apex domain for cookie search).
    pub fn www_base_url(self) -> &'static str {
        match self {
            Self::Global => "https://www.minimax.io",
            Self::ChinaMainland => "https://www.minimaxi.com",
        }
    }

    /// Remains-API URL (platform host) — the coding-plan quota endpoint.
    pub fn coding_plan_remains_url(self) -> String {
        format!(
            "{}/v1/api/openplatform/coding_plan/remains",
            self.base_url()
        )
    }

    pub fn www_remains_url(self) -> String {
        format!(
            "{}/v1/api/openplatform/coding_plan/remains",
            self.www_base_url()
        )
    }
}

/// Cookie domain for the browser import UI, driven by the selected region.
pub fn cookie_domain_for_region(value: Option<&str>) -> &'static str {
    MiniMaxRegion::from_settings_value(value).cookie_domain()
}

const CODING_PLAN_PATH: &str = "/user-center/payment/coding-plan";
const CODING_PLAN_QUERY: &str = "cycle_type=3";
/// Upstream #4832: the current China console and its quota endpoint.
const CN_CONSOLE_ORIGIN: &str = "https://platform.minimax.cn";
const CN_CODING_PLAN_URL: &str = "https://platform.minimax.cn/console/usage";
const CN_REMAINS_PERCENT_URL: &str =
    "https://www.minimax.cn/backend/account/token_plan/remains_percent";
/// The cookie domain of the current China console.
const CN_COOKIE_DOMAIN: &str = "minimax.cn";

/// Per-request timeout on the current China console, so a hanging console
/// leaves time for the legacy console and the API-key fallback.
const CN_CONSOLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// The console hosts one cookie session is sent to, in the order tried.
/// Upstream #4832 added the current China console; a browser cookie is never
/// sent to the other console's hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebEndpoints {
    pub region: MiniMaxRegion,
    pub coding_plan_url: String,
    pub remains_urls: Vec<String>,
    pub referer: String,
    /// Billing and the Token Plan fallback, which live on the legacy hosts.
    pub legacy_extras: bool,
    /// Overrides the client's 30 s per-request timeout.
    pub request_timeout: Option<std::time::Duration>,
    /// A quota reply of 1016 "invalid api key" means a stale session
    /// (`AuthRequired`), not an error to show.
    pub invalid_key_is_stale_session: bool,
    /// The usage page follows same-origin redirects (the legacy consoles).
    /// When false, any redirect moves on to the quota API.
    pub page_follows_redirects: bool,
}

impl MiniMaxRegion {
    /// Cookie search domains — apex so `cookies.rs::domain_matches` suffix-matches
    /// `platform.`/`www.` subdomains and parent-scoped session cookies.
    pub fn cookie_search_domains(self) -> &'static [&'static str] {
        match self {
            Self::Global => &["minimax.io"],
            Self::ChinaMainland => &[CN_COOKIE_DOMAIN, "minimaxi.com"],
        }
    }

    pub fn coding_plan_url(self) -> String {
        if self == Self::ChinaMainland {
            return CN_CODING_PLAN_URL.to_string();
        }
        format!(
            "{}{}?{}",
            self.base_url(),
            CODING_PLAN_PATH,
            CODING_PLAN_QUERY
        )
    }

    /// The region's legacy console, the only hosts before upstream #4832.
    pub fn legacy_endpoints(self) -> WebEndpoints {
        let page = format!("{}{}", self.base_url(), CODING_PLAN_PATH);
        WebEndpoints {
            region: self,
            coding_plan_url: format!("{page}?{CODING_PLAN_QUERY}"),
            remains_urls: vec![self.coding_plan_remains_url(), self.www_remains_url()],
            referer: page,
            legacy_extras: true,
            request_timeout: None,
            invalid_key_is_stale_session: false,
            page_follows_redirects: true,
        }
    }

    /// Hosts for a browser cookie read from `domain`: a `minimax.cn` session
    /// stays on the current China console, any other on the legacy console.
    pub fn browser_cookie_endpoints(self, domain: &str) -> WebEndpoints {
        if self == Self::ChinaMainland && domain == CN_COOKIE_DOMAIN {
            self.current_china_console_endpoints()
        } else {
            self.legacy_endpoints()
        }
    }

    /// The current China console (upstream #4832).
    fn current_china_console_endpoints(self) -> WebEndpoints {
        WebEndpoints {
            region: self,
            coding_plan_url: CN_CODING_PLAN_URL.to_string(),
            remains_urls: vec![CN_REMAINS_PERCENT_URL.to_string()],
            referer: CN_CODING_PLAN_URL.to_string(),
            legacy_extras: false,
            request_timeout: Some(CN_CONSOLE_TIMEOUT),
            invalid_key_is_stale_session: true,
            page_follows_redirects: false,
        }
    }

    /// Consoles for a pasted or stored header, whose domain is unknown, in
    /// order: in China the current console, then the legacy console with
    /// the same header. Only a success skips a later console; the last
    /// console's own answer is the result.
    pub fn stored_cookie_legs(self) -> Vec<WebEndpoints> {
        if self == Self::ChinaMainland {
            vec![
                self.current_china_console_endpoints(),
                self.legacy_endpoints(),
            ]
        } else {
            vec![self.legacy_endpoints()]
        }
    }

    /// `Origin` for a console request: the current China console for its
    /// own URLs, else the region's platform host.
    pub fn request_origin(self, url: &str) -> &'static str {
        if url.starts_with(CN_CONSOLE_ORIGIN) || url.starts_with(CN_REMAINS_PERCENT_URL) {
            CN_CONSOLE_ORIGIN
        } else {
            self.base_url()
        }
    }

    pub fn billing_history_url(self) -> String {
        format!("{}/account/amount", self.base_url())
    }
}
