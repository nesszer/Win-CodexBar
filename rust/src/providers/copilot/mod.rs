//! GitHub Copilot provider implementation
//!
//! Fetches usage data from GitHub's Copilot API using stored OAuth token

mod api;
pub mod device_flow;
pub(crate) mod endpoints;
pub mod login;
#[cfg(test)]
pub(crate) mod test_server;

use crate::core::{ALL_PLATFORMS, ProviderSetup, SetupInput, SetupMethod, SetupRoute, SetupStatus};
use async_trait::async_trait;

use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, SourceMode,
};

pub use api::{CopilotApi, SEAT_CREDIT_WINDOW_ID};

/// Reset-window pace (upstream `CopilotProviderDescriptor.pace`, v0.70.0): any
/// window with a reset date; a window without a length takes the calendar
/// month ending at the reset.
pub(crate) const PACE_CAPABILITY: crate::core::ProviderPaceCapability =
    crate::core::ProviderPaceCapability {
        reset_window_pace: crate::core::PaceWindowRule::ResetDatePresent,
        inferred_monthly_duration: crate::core::PaceDurationRule::WindowDurationMissing,
    };

/// GitHub Copilot provider for fetching AI usage limits
pub struct CopilotProvider {
    api: CopilotApi,
}

impl CopilotProvider {
    pub fn new() -> Self {
        Self {
            api: CopilotApi::new(),
        }
    }
}

impl Default for CopilotProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// Setup routes shown by `config providers`. Names only, never values.
const SETUP: ProviderSetup = ProviderSetup {
    status: SetupStatus::Declared,
    routes: &[
        SetupRoute {
            id: "device-login",
            method: SetupMethod::DeviceCode,
            platforms: ALL_PLATFORMS,
            required_inputs: &[],
            command: Some("codexbar config login --provider copilot"),
            hint: "Authorize GitHub's device code to save a Copilot token account.",
        },
        SetupRoute {
            id: "github-token",
            method: SetupMethod::Token,
            platforms: ALL_PLATFORMS,
            required_inputs: &[SetupInput {
                id: "github-token",
                config_fields: &["api_key", "accounts[].token"],
                environment_variables: &[],
            }],
            command: None,
            hint: "Supply a GitHub token accepted by the Copilot usage API.",
        },
    ],
    optional_capabilities: &[],
};

#[async_trait]
impl Provider for CopilotProvider {
    fn setup(&self) -> ProviderSetup {
        SETUP
    }
    fn automatic_metric_prioritizes_exhausted_window(&self) -> bool {
        false
    }

    fn explicit_preference_falls_through_to_automatic(&self) -> bool {
        false
    }

    fn automatic_metric_missing_core_is_terminal(&self) -> bool {
        false
    }

    fn id(&self) -> ProviderId {
        ProviderId::Copilot
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching GitHub Copilot usage via GitHub OAuth");

        let token = self.api.load_token(ctx.api_key.as_deref(), None)?;
        match self
            .api
            .fetch_usage_with_token(&token, None, ctx.seat_credit_entitlement)
            .await
        {
            Ok(usage) => Ok(ProviderFetchResult::new(usage, "oauth")),
            Err(e) => {
                tracing::warn!("Copilot API fetch failed: {}", e);
                Err(e)
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }

    fn supports_oauth(&self) -> bool {
        true
    }
}
