//! Provider-owned settings defaults: dashboard URLs, API-key environment
//! variable names and gateway defaults shared with the settings catalog.

/// Atlas Cloud console URL.
pub const ATLASCLOUD_DASHBOARD_URL: &str = "https://www.atlascloud.ai/console";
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
