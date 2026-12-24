//! Higgsfield plan credits balance.
//!
//! Ported from upstream CodexBar (`Providers/Higgsfield/HiggsfieldProviderDescriptor.swift`,
//! `HiggsfieldSession.swift`, `Resources/Plugins/higgsfield.ts`, upstream #5475).
//! Reads only the existing Higgsfield CLI session and selected workspace; one
//! `GET https://fnf-api-gw.higgsfield.ai/fnf/developer/v2alpha/account/balance`
//! per refresh. The token is never logged, response bodies are never echoed in
//! errors, and the CLI files are never written.

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use reqwest::{Client, StatusCode, header::ACCEPT};
use serde_json::Value;

use crate::core::{
    FetchContext, Provider, ProviderDisplayDetail, ProviderError, ProviderFetchResult, ProviderId,
    RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{BoundedBodyError, format, read_bounded_response};

const API_BASE: &str = "https://fnf-api-gw.higgsfield.ai";
#[doc(hidden)]
pub const BALANCE_PATH: &str = "/fnf/developer/v2alpha/account/balance";
pub const WORKSPACE_ENV: &str = "HIGGSFIELD_WORKSPACE_ID";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SECTION: &str = "Credits";
const USER_AGENT: &str = concat!("CodexBar/", env!("CARGO_PKG_VERSION"));

const SIGN_IN: &str =
    "Run higgsfield auth login and select a workspace with higgsfield workspace set <id>.";
const RATE_LIMITED: &str = "Higgsfield is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "Higgsfield request failed. Try refreshing later.";
const UNRECOGNIZED: &str =
    "Higgsfield returned an unrecognized response. Update CodexBar and try again.";

pub struct HiggsfieldProvider {
    client: Client,
    base_url: String,
    config_dir: Option<PathBuf>,
    workspace_env: Option<String>,
}

struct Session {
    token: String,
    workspace_id: String,
}

struct Balance {
    credits: f64,
    plan: Option<String>,
}

impl HiggsfieldProvider {
    pub fn new() -> Self {
        Self::with_parts(
            API_BASE,
            dirs::home_dir().map(|home| home.join(".config").join("higgsfield")),
            std::env::var(WORKSPACE_ENV).ok(),
        )
    }

    #[doc(hidden)]
    pub fn with_parts(
        base_url: &str,
        config_dir: Option<PathBuf>,
        workspace_env: Option<String>,
    ) -> Self {
        let workspace_env = workspace_env
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        Self {
            client: crate::core::credentialed_http_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(REQUEST_TIMEOUT)
                .build()
                .unwrap_or_else(|_| Client::new()),
            base_url: base_url.trim_end_matches('/').to_owned(),
            config_dir,
            workspace_env,
        }
    }

    fn read_session(&self) -> Result<Session, ProviderError> {
        self.try_read_session().ok_or_else(sign_in_error)
    }

    fn try_read_session(&self) -> Option<Session> {
        let directory = self.config_dir.as_deref()?;
        let workspace_id = self.resolve_workspace(directory)?;
        let credentials = read_json(&directory.join("credentials.json"))?;
        let object = credentials.as_object()?;
        let token_type = object.get("token_type").and_then(Value::as_str)?;
        if !token_type.eq_ignore_ascii_case("bearer") {
            return None;
        }
        let expires_at = object.get("expires_at").and_then(Value::as_f64)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_secs_f64();
        if !expires_at.is_finite() || expires_at <= now {
            return None;
        }
        let token = object.get("access_token").and_then(Value::as_str)?.trim();
        if token.is_empty() || token.chars().any(char::is_whitespace) {
            return None;
        }
        Some(Session {
            token: token.to_owned(),
            workspace_id,
        })
    }

    fn resolve_workspace(&self, directory: &Path) -> Option<String> {
        let raw = if let Some(value) = &self.workspace_env {
            value.clone()
        } else {
            let config = read_json(&directory.join("config.json"))?;
            config
                .as_object()?
                .get("workspace_id")
                .and_then(Value::as_str)?
                .to_owned()
        };
        let workspace = raw.trim();
        if workspace.len() != 36 {
            return None;
        }
        let parsed = uuid::Uuid::parse_str(workspace).ok()?;
        Some(parsed.to_string())
    }

    async fn fetch_api(&self, _ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        let session = self.read_session()?;
        let response = self
            .client
            .get(format!("{}{BALANCE_PATH}", self.base_url))
            .bearer_auth(&session.token)
            .header("hf-workspace-id", &session.workspace_id)
            .header(ACCEPT, "application/json")
            .header("User-Agent", USER_AGENT)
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
        Ok(build_result(balance.credits, balance.plan.as_deref()))
    }
}

impl Default for HiggsfieldProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for HiggsfieldProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Higgsfield
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::OAuth => self.fetch_api(ctx).await,
            SourceMode::Web | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }
}

fn read_json(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn sign_in_error() -> ProviderError {
    ProviderError::NotInstalled(SIGN_IN.into())
}

fn status_error(status: StatusCode) -> ProviderError {
    match status.as_u16() {
        401 | 403 => ProviderError::Other(SIGN_IN.into()),
        429 => ProviderError::Other(RATE_LIMITED.into()),
        _ => ProviderError::Other(REQUEST_FAILED.into()),
    }
}

fn unrecognized() -> ProviderError {
    ProviderError::Parse(UNRECOGNIZED.into())
}

/// `{"credits":<credits>,"subscription_plan_type":"<plan>"}`. `credits` must
/// be a finite non-negative number; a missing or malformed value fails closed
/// instead of defaulting to zero. `email` is ignored and the plan is used only
/// when it is a non-empty string after trimming.
fn parse_balance(body: &[u8]) -> Result<Balance, ProviderError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| unrecognized())?;
    let object = value.as_object().ok_or_else(unrecognized)?;
    let credits = object
        .get("credits")
        .and_then(Value::as_f64)
        .filter(|credits| credits.is_finite() && *credits >= 0.0)
        .ok_or_else(unrecognized)?;
    let plan = object
        .get("subscription_plan_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|plan| !plan.is_empty())
        .map(str::to_owned);
    Ok(Balance { credits, plan })
}

fn row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value).and_then(|row| row.with_section_title(SECTION))
}

fn build_result(credits: f64, plan: Option<&str>) -> ProviderFetchResult {
    let value = format::number(credits, 6);
    // Upstream declares no primary meter, but the snapshot needs one. The
    // balance is the informational headline value (hidden on the card, shown
    // as the CLI brief line); no reset or percentage is inferred.
    let mut usage = UsageSnapshot::new(
        RateWindow::informational(value.clone())
            .hidden_on_card()
            .with_description_as_detail(),
    )
    .with_primary_label("Balance");
    if let Some(plan) = plan {
        usage = usage.with_login_method(plan);
    }
    let rows = [row("balance", "Balance", value)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    ProviderFetchResult::new(usage, "oauth").with_display_details(rows)
}
