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
pub(crate) fn cookie_domain_for_region(value: Option<&str>) -> &'static str {
    MiniMaxRegion::from_settings_value(value).cookie_domain()
}
