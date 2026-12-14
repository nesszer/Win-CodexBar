//! Static setup guidance a provider declares for `codexbar config providers`.
//!
//! Declarations hold names only: config field names, environment variable names and
//! command strings. They never hold values, and reading them never touches credentials,
//! auth, cookies or the network. Routes are alternatives. The required inputs inside one
//! route are all needed together. Optional capabilities only add enrichment.

use serde::Serialize;

/// Whether a provider declared any setup guidance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SetupStatus {
    /// The provider declared no routes. This does not mean that no setup is needed.
    Unknown,
    /// The provider declared its routes.
    Declared,
}

/// How a route obtains its credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SetupMethod {
    DeviceCode,
    Token,
    ApiKey,
    CookieHeader,
    BrowserSession,
}

/// Platforms a route applies to. `macOS` and `linux` keep upstream's spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum SetupPlatform {
    #[serde(rename = "windows")]
    Windows,
    #[serde(rename = "macOS")]
    MacOS,
    #[serde(rename = "linux")]
    Linux,
}

/// Every platform this CLI build runs on. Routes that need no platform-only app declare it.
pub const ALL_PLATFORMS: &[SetupPlatform] = &[
    SetupPlatform::Windows,
    SetupPlatform::MacOS,
    SetupPlatform::Linux,
];

/// One input a route needs. `config_fields` and `environment_variables` name every place
/// the input can come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupInput {
    pub id: &'static str,
    pub config_fields: &'static [&'static str],
    pub environment_variables: &'static [&'static str],
}

/// One way to set a provider up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupRoute {
    pub id: &'static str,
    pub method: SetupMethod,
    pub platforms: &'static [SetupPlatform],
    pub required_inputs: &'static [SetupInput],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<&'static str>,
    pub hint: &'static str,
}

/// Optional enrichment that needs its own routes. It is not a prerequisite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupCapability {
    pub id: &'static str,
    pub hint: &'static str,
    pub routes: &'static [SetupRoute],
}

/// The `setup` object of one `config providers` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSetup {
    pub status: SetupStatus,
    pub routes: &'static [SetupRoute],
    pub optional_capabilities: &'static [SetupCapability],
}

impl ProviderSetup {
    /// What a provider without declarations reports.
    pub const UNKNOWN: ProviderSetup = ProviderSetup {
        status: SetupStatus::Unknown,
        routes: &[],
        optional_capabilities: &[],
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wire_names_match_the_upstream_schema() {
        assert_eq!(
            serde_json::to_value(SetupStatus::Unknown).unwrap(),
            "unknown"
        );
        assert_eq!(
            serde_json::to_value(SetupStatus::Declared).unwrap(),
            "declared"
        );
        assert_eq!(
            serde_json::to_value(SetupMethod::DeviceCode).unwrap(),
            "deviceCode"
        );
        assert_eq!(serde_json::to_value(SetupMethod::ApiKey).unwrap(), "apiKey");
        assert_eq!(
            serde_json::to_value(SetupMethod::CookieHeader).unwrap(),
            "cookieHeader"
        );
        assert_eq!(
            serde_json::to_value(SetupMethod::BrowserSession).unwrap(),
            "browserSession"
        );
        assert_eq!(serde_json::to_value(SetupPlatform::MacOS).unwrap(), "macOS");
        assert_eq!(serde_json::to_value(SetupPlatform::Linux).unwrap(), "linux");
        assert_eq!(
            serde_json::to_value(SetupPlatform::Windows).unwrap(),
            "windows"
        );
        assert_eq!(
            serde_json::to_value(ProviderSetup::UNKNOWN).unwrap(),
            json!({"status": "unknown", "routes": [], "optionalCapabilities": []})
        );
    }
}
