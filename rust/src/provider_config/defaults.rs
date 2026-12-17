//! Provider-owned settings defaults: dashboard URLs, API-key environment
//! variable names and gateway defaults shared with the settings catalog.

use std::time::Duration;

/// Atlas Cloud console URL.
pub const ATLASCLOUD_DASHBOARD_URL: &str = "https://www.atlascloud.ai/console";
/// Antigravity usage-decrease tolerance for burndown history, in percent.
pub const ANTIGRAVITY_USAGE_DECREASE_TOLERANCE_PERCENT: f64 = 2.5;
/// Abacus AI credits label.
pub const ABACUS_CREDITS_LABEL: &str = "Credits";
/// TypeSafe billing console URL.
pub const TYPESAFE_BILLING_URL: &str = "https://console.typesafe.ai/billing";
/// Sakana AI billing console URL.
pub const SAKANA_BILLING_URL: &str = "https://console.sakana.ai/billing";
/// Qwen Cloud token-plan dashboard URL.
pub const QWENCLOUD_DASHBOARD_URL: &str =
    "https://home.qwencloud.com/billing/subscription/token-plan-individual";
/// Notion AI dashboard URL.
pub const NOTION_DASHBOARD_URL: &str = "https://app.notion.com/";
/// Replicate billing console URL.
pub const REPLICATE_BILLING_URL: &str = "https://replicate.com/account/billing";
/// Raycast settings URL.
pub const RAYCAST_SETTINGS_URL: &str = "https://www.raycast.com/settings";
/// Kimi monthly membership pool extra-window id.
pub const KIMI_MONTHLY_WINDOW_ID: &str = "kimi-monthly";
/// Neuralwatt minimum delay between token-account refreshes.
pub const NEURALWATT_MIN_DELAY_BETWEEN_ACCOUNT_REFRESHES: Duration = Duration::from_secs(1);
/// Synthetic API key environment variable.
pub const SYNTHETIC_API_KEY_ENV: &str = "SYNTHETIC_API_KEY";
/// Tavily API key environment variable.
pub const TAVILY_API_KEY_ENV: &str = "TAVILY_API_KEY";
/// Exa team-management service key environment variable.
pub const EXA_SERVICE_KEY_ENV: &str = "EXA_SERVICE_KEY";
/// ClawRouter API key environment variable.
pub const CLAWROUTER_API_KEY_ENV: &str = "CLAWROUTER_API_KEY";
/// IBM Bob (BobShell) API key environment variable.
pub const IBMBOB_API_KEY_ENV: &str = "BOBSHELL_API_KEY";
/// Sail Research API key environment variable.
pub const SAILRESEARCH_API_KEY_ENV: &str = "SAIL_API_KEY";
/// Linkup API key environment variable.
pub const LINKUP_API_KEY_ENV: &str = "LINKUP_API_KEY";
/// Wayfinder local gateway default URL.
pub const WAYFINDER_DEFAULT_GATEWAY_URL: &str = "http://127.0.0.1:8088";
