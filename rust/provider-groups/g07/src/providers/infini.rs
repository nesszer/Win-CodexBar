//! Infini AI Coding Plan Provider

use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, RateWindow, SourceMode,
    UsageSnapshot,
};

/// Infini AI Coding Plan 用量数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InfiniUsage {
    #[serde(rename = "5_hour")]
    pub five_hour: UsagePeriod,
    #[serde(rename = "7_day")]
    pub seven_day: UsagePeriod,
    #[serde(rename = "30_day")]
    pub thirty_day: UsagePeriod,
}

/// 单个时间周期的用量数据
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsagePeriod {
    pub quota: u64,
    pub used: u64,
    pub remain: u64,
}

/// Infini 套餐类型
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanType {
    Lite,
    Pro,
    Unknown,
}

impl InfiniUsage {
    /// 根据配额判断套餐类型
    pub fn plan_type(&self) -> PlanType {
        match self.five_hour.quota {
            1000 => PlanType::Lite,
            5000 => PlanType::Pro,
            _ => PlanType::Unknown,
        }
    }

    /// 5小时周期使用百分比
    pub fn five_hour_percentage(&self) -> f64 {
        if self.five_hour.quota == 0 {
            return 0.0;
        }
        (self.five_hour.used as f64 / self.five_hour.quota as f64) * 100.0
    }

    /// 7天周期使用百分比
    pub fn seven_day_percentage(&self) -> f64 {
        if self.seven_day.quota == 0 {
            return 0.0;
        }
        (self.seven_day.used as f64 / self.seven_day.quota as f64) * 100.0
    }

    /// 30天周期使用百分比
    pub fn thirty_day_percentage(&self) -> f64 {
        if self.thirty_day.quota == 0 {
            return 0.0;
        }
        (self.thirty_day.used as f64 / self.thirty_day.quota as f64) * 100.0
    }
}

/// Infini API 客户端
#[derive(Debug, Clone)]
pub struct InfiniClient {
    api_key: String,
    base_url: String,
    client: Client,
}

/// Infini API 错误类型
#[derive(Debug, Error)]
pub enum InfiniError {
    #[error("HTTP request failed: {0}")]
    HttpError(#[from] reqwest::Error),

    #[error("Unauthorized: invalid API key")]
    Unauthorized,

    #[error("Rate limited: {0}")]
    RateLimited(String),

    #[error("Server error: {0}")]
    ServerError(String),

    #[error("Parse error: {0}")]
    ParseError(String),
}

impl InfiniClient {
    pub const DEFAULT_BASE_URL: &'static str = "https://cloud.infini-ai.com";

    pub fn new(api_key: String) -> Self {
        Self {
            api_key,
            base_url: Self::DEFAULT_BASE_URL.to_string(),
            client: crate::core::apply_app_proxy(Client::builder())
                .build()
                .unwrap_or_else(|_| Client::new()),
        }
    }

    pub fn with_base_url(mut self, base_url: String) -> Self {
        self.base_url = base_url;
        self
    }

    /// Get the configured base URL
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub async fn fetch_usage(&self) -> Result<InfiniUsage, InfiniError> {
        let url = format!("{}/maas/coding/usage", self.base_url);

        let response = self
            .client
            .get(&url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .send()
            .await?;

        let status = response.status();

        match status.as_u16() {
            200 => {
                let text = response
                    .text()
                    .await
                    .map_err(|e| InfiniError::ParseError(e.to_string()))?;
                serde_json::from_str(&text)
                    .map_err(|e| InfiniError::ParseError(format!("{}: {}", e, text)))
            }
            401 => Err(InfiniError::Unauthorized),
            429 => {
                let body = response.text().await.unwrap_or_default();
                Err(InfiniError::RateLimited(body))
            }
            500..=599 => {
                let body = response.text().await.unwrap_or_default();
                Err(InfiniError::ServerError(body))
            }
            _ => match response.error_for_status() {
                Err(e) => Err(InfiniError::HttpError(e)),
                Ok(_) => Err(InfiniError::ServerError(format!(
                    "unexpected HTTP status {}",
                    status.as_u16()
                ))),
            },
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::items_after_test_module,
    reason = "test module is defined before helper functions that support it"
)]
mod tests {
    use super::*;

    #[test]
    fn test_infini_usage_deserialization() {
        let json = r#"{
            "5_hour": {"quota": 5000, "used": 1000, "remain": 4000},
            "7_day": {"quota": 30000, "used": 5000, "remain": 25000},
            "30_day": {"quota": 60000, "used": 10000, "remain": 50000}
        }"#;
        let usage: InfiniUsage = serde_json::from_str(json).unwrap();
        assert_eq!(usage.five_hour.quota, 5000);
        assert_eq!(usage.seven_day.used, 5000);
        assert_eq!(usage.thirty_day.remain, 50000);
    }

    #[test]
    fn test_plan_type_pro() {
        let usage = InfiniUsage {
            five_hour: UsagePeriod {
                quota: 5000,
                used: 1000,
                remain: 4000,
            },
            seven_day: UsagePeriod {
                quota: 30000,
                used: 5000,
                remain: 25000,
            },
            thirty_day: UsagePeriod {
                quota: 60000,
                used: 10000,
                remain: 50000,
            },
        };
        assert_eq!(usage.plan_type(), PlanType::Pro);
    }

    #[test]
    fn test_plan_type_lite() {
        let usage = InfiniUsage {
            five_hour: UsagePeriod {
                quota: 1000,
                used: 500,
                remain: 500,
            },
            seven_day: UsagePeriod {
                quota: 7000,
                used: 3500,
                remain: 3500,
            },
            thirty_day: UsagePeriod {
                quota: 30000,
                used: 15000,
                remain: 15000,
            },
        };
        assert_eq!(usage.plan_type(), PlanType::Lite);
    }

    #[test]
    fn test_percentage_calculation() {
        let usage = InfiniUsage {
            five_hour: UsagePeriod {
                quota: 5000,
                used: 2500,
                remain: 2500,
            },
            seven_day: UsagePeriod {
                quota: 30000,
                used: 15000,
                remain: 15000,
            },
            thirty_day: UsagePeriod {
                quota: 60000,
                used: 30000,
                remain: 30000,
            },
        };
        assert_eq!(usage.five_hour_percentage(), 50.0);
        assert_eq!(usage.seven_day_percentage(), 50.0);
        assert_eq!(usage.thirty_day_percentage(), 50.0);
    }

    #[test]
    fn test_zero_quota_percentage() {
        let usage = InfiniUsage {
            five_hour: UsagePeriod {
                quota: 0,
                used: 0,
                remain: 0,
            },
            seven_day: UsagePeriod {
                quota: 0,
                used: 0,
                remain: 0,
            },
            thirty_day: UsagePeriod {
                quota: 0,
                used: 0,
                remain: 0,
            },
        };
        assert_eq!(usage.five_hour_percentage(), 0.0);
        assert_eq!(usage.seven_day_percentage(), 0.0);
        assert_eq!(usage.thirty_day_percentage(), 0.0);
    }

    // Cases moved from the never-compiled rust/tests/providers/test_infini.rs.

    async fn usage_server(status: usize, body: &str) -> (mockito::ServerGuard, mockito::Mock) {
        let mut server = mockito::Server::new_async().await;
        let mock = server
            .mock("GET", "/maas/coding/usage")
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .create_async()
            .await;
        (server, mock)
    }

    #[tokio::test]
    async fn client_fetch_usage_success() {
        let (server, mock) = usage_server(
            200,
            r#"{
            "5_hour": {"quota": 5000, "used": 1000, "remain": 4000},
            "7_day": {"quota": 30000, "used": 5000, "remain": 25000},
            "30_day": {"quota": 60000, "used": 10000, "remain": 50000}
        }"#,
        )
        .await;
        let client = InfiniClient::new("sk-cp-test-key".to_string()).with_base_url(server.url());

        let usage = client.fetch_usage().await.unwrap();

        mock.assert_async().await;
        assert_eq!(usage.five_hour.quota, 5000);
        assert_eq!(usage.seven_day.used, 5000);
    }

    #[tokio::test]
    async fn client_fetch_usage_unauthorized() {
        let (server, mock) = usage_server(401, "").await;
        let client = InfiniClient::new("invalid-key".to_string()).with_base_url(server.url());

        let result = client.fetch_usage().await;

        mock.assert_async().await;
        assert!(matches!(result, Err(InfiniError::Unauthorized)));
    }

    #[tokio::test]
    async fn client_fetch_usage_reports_unexpected_statuses_without_panicking() {
        for status in [201, 202, 204, 304] {
            let (server, mock) = usage_server(status, "").await;
            let client =
                InfiniClient::new("sk-cp-test-key".to_string()).with_base_url(server.url());

            let error = client.fetch_usage().await.unwrap_err();

            mock.assert_async().await;
            assert!(matches!(error, InfiniError::ServerError(_)), "{error:?}");
            let message = error.to_string();
            assert!(message.contains(&status.to_string()), "{message}");
            assert!(!message.contains("sk-cp-test-key"), "{message}");
        }
    }

    #[tokio::test]
    async fn client_fetch_usage_not_found_is_an_http_error() {
        let (server, mock) = usage_server(404, "").await;
        let client = InfiniClient::new("sk-cp-test-key".to_string()).with_base_url(server.url());

        let error = client.fetch_usage().await.unwrap_err();

        mock.assert_async().await;
        assert!(matches!(error, InfiniError::HttpError(_)), "{error:?}");
    }

    #[tokio::test]
    async fn provider_fetch_usage_success() {
        let (server, mock) = usage_server(
            200,
            r#"{
            "5_hour": {"quota": 5000, "used": 2500, "remain": 2500},
            "7_day": {"quota": 30000, "used": 15000, "remain": 15000},
            "30_day": {"quota": 60000, "used": 30000, "remain": 30000}
        }"#,
        )
        .await;
        let provider = InfiniProvider::new(String::new()).with_base_url(server.url());
        let ctx = FetchContext {
            api_key: Some("sk-cp-test-key".to_string()),
            ..Default::default()
        };

        let result = provider.fetch_usage(&ctx).await.unwrap();

        mock.assert_async().await;
        assert_eq!(result.usage.primary.used_percent, 50.0);
        let secondary = result.usage.secondary.expect("7-day window");
        assert_eq!(secondary.used_percent, 50.0);
    }

    #[tokio::test]
    async fn provider_fetch_usage_unauthorized() {
        let (server, mock) = usage_server(401, "").await;
        let provider = InfiniProvider::new(String::new()).with_base_url(server.url());
        let ctx = FetchContext {
            api_key: Some("invalid-key".to_string()),
            ..Default::default()
        };

        let result = provider.fetch_usage(&ctx).await;

        mock.assert_async().await;
        assert!(result.is_err());
    }

    #[test]
    fn environment_key_loses_one_quote_pair() {
        for (raw, expected) in [
            ("sk-test", Some("sk-test")),
            ("\"sk-test\"", Some("sk-test")),
            ("'sk-test'", Some("sk-test")),
            ("  'sk-test'  ", Some("sk-test")),
            ("\"'sk-test'\"", Some("'sk-test'")),
            ("\"", None),
            ("'", None),
            ("", None),
        ] {
            let key = InfiniProvider::read_api_key(|name| {
                (name == "INFINI_API_KEY").then(|| raw.to_string())
            });
            assert_eq!(key.as_deref(), expected, "{raw:?}");
        }
    }
}

// ==================== InfiniProvider ====================

/// Infini AI Provider 实现
pub struct InfiniProvider {
    client: InfiniClient,
}

impl InfiniProvider {
    /// 创建新的 InfiniProvider
    pub fn new(api_key: String) -> Self {
        Self {
            client: InfiniClient::new(api_key),
        }
    }

    /// 设置自定义 API 基础 URL（用于测试）
    pub fn with_base_url(mut self, base_url: String) -> Self {
        self.client = self.client.with_base_url(base_url);
        self
    }

    /// 从环境变量读取 API Key
    fn read_api_key(lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
        crate::providers::env_api_key(&["INFINI_API_KEY"], lookup)
    }
}

impl Default for InfiniProvider {
    fn default() -> Self {
        Self::new(String::new())
    }
}

#[async_trait]
impl Provider for InfiniProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Infini
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching Infini usage");

        // Determine which client to use while preserving the configured base_url
        let client = if let Some(ref api_key) = ctx.api_key {
            if api_key.is_empty() {
                return Err(ProviderError::AuthRequired);
            }
            // Use provided key but preserve the base_url from self.client
            InfiniClient::new(api_key.clone()).with_base_url(self.client.base_url().to_string())
        } else if let Some(env_key) = Self::read_api_key(|name| std::env::var(name).ok()) {
            // Use env key but preserve the base_url from self.client
            InfiniClient::new(env_key).with_base_url(self.client.base_url().to_string())
        } else if !self.client.api_key.is_empty() {
            // Use the pre-configured client (has custom base_url if set via with_base_url)
            self.client.clone()
        } else {
            return Err(ProviderError::AuthRequired);
        };

        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => {
                let usage = client.fetch_usage().await.map_err(|e| match e {
                    InfiniError::Unauthorized => ProviderError::AuthRequired,
                    InfiniError::RateLimited(msg) => {
                        ProviderError::Other(format!("Rate limited: {}", msg))
                    }
                    InfiniError::ServerError(msg) => {
                        ProviderError::Other(format!("Server error: {}", msg))
                    }
                    InfiniError::ParseError(msg) => ProviderError::Parse(msg),
                    InfiniError::HttpError(e) => ProviderError::Network(e),
                })?;

                // 创建 primary rate window (5-hour)
                let primary = RateWindow::new(usage.five_hour_percentage());

                // 创建 secondary rate window (7-day)
                let secondary = RateWindow::new(usage.seven_day_percentage());

                // 创建 tertiary rate window (30-day)
                let tertiary = RateWindow::new(usage.thirty_day_percentage());

                // 构建使用快照
                let snapshot = UsageSnapshot::new(primary)
                    .with_secondary(secondary)
                    .with_tertiary(tertiary)
                    .with_login_method(usage.plan_type().to_string());

                Ok(ProviderFetchResult::new(snapshot, "web"))
            }
            SourceMode::Cli => Err(ProviderError::UnsupportedSource(SourceMode::Cli)),
            SourceMode::OAuth => Err(ProviderError::UnsupportedSource(SourceMode::OAuth)),
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }
}

impl std::fmt::Display for PlanType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanType::Lite => write!(f, "Infini Lite"),
            PlanType::Pro => write!(f, "Infini Pro"),
            PlanType::Unknown => write!(f, "Infini"),
        }
    }
}
