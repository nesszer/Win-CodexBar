//! GitHub Copilot API client for fetching usage information.
//!
//! Uses a GitHub OAuth token for GitHub's Copilot usage endpoint. The primary
//! path is app-managed device OAuth/token accounts; legacy API key and Windows
//! Credential Manager tokens remain supported as fallbacks.

use super::endpoints::GitHubEndpoints;
use crate::core::{NamedRateWindow, ProviderError, RateWindow, UsageSnapshot};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Map, Value};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const DEFAULT_GITHUB_HOST: &str = "github.com";
const COPILOT_USAGE_PATH: &str = "/copilot_internal/user";
const GITHUB_USER_PATH: &str = "/user";

/// Stable id of the Automatic-only seat-credit fallback lane minted by
/// `append_seat_credit_window`. Shell selection code consumes this constant;
/// renaming the id must fail loudly instead of silently disabling the
/// fallback.
pub const SEAT_CREDIT_WINDOW_ID: &str = "copilot-seat-credits";

// Credential Manager targets to try
const CREDENTIAL_TARGETS: &[&str] = &[
    "codexbar-copilot",       // Our own storage
    "git:https://github.com", // GitHub CLI / Git Credential Manager
    "github.com",             // Alternative format
];

/// Basic GitHub identity for labeling OAuth token accounts.
#[derive(Debug, Clone, Deserialize)]
pub struct GitHubIdentity {
    pub login: String,
    pub id: Option<u64>,
    pub name: Option<String>,
}

/// Copilot API client.
pub struct CopilotApi {
    client: reqwest::Client,
    endpoints: GitHubEndpoints,
}

impl CopilotApi {
    pub fn new() -> Self {
        Self::with_endpoints(GitHubEndpoints::from_env())
    }

    pub(crate) fn with_endpoints(endpoints: GitHubEndpoints) -> Self {
        let client = crate::core::credentialed_http_client_builder()
            .use_rustls_tls()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self { client, endpoints }
    }

    /// Builds an API URL. The enterprise host picks the API host, unless an
    /// endpoint override is set; then the override root replaces it.
    fn api_url(&self, github_host: Option<&str>, path: &str) -> String {
        if self.endpoints.overridden {
            format!("{}{path}", self.endpoints.api_root)
        } else {
            github_api_url(github_host, path)
        }
    }

    /// Fetch usage information from Copilot API with an already-resolved
    /// OAuth token, optionally targeting an enterprise GitHub host.
    /// `github.com` maps to `api.github.com`; an enterprise host maps to
    /// `api.<host>` unless it already starts with `api.`.
    pub async fn fetch_usage_with_token(
        &self,
        token: &str,
        github_host: Option<&str>,
        seat_credit_entitlement: Option<f64>,
    ) -> Result<UsageSnapshot, ProviderError> {
        let request = self
            .client
            .get(self.api_url(github_host, COPILOT_USAGE_PATH))
            .header("Authorization", format!("token {}", token.trim()))
            .header("Accept", "application/json")
            .header("Editor-Version", "vscode/1.96.2")
            .header("Editor-Plugin-Version", "copilot-chat/0.26.7")
            .header("User-Agent", "GitHubCopilotChat/0.26.7")
            .header("X-Github-Api-Version", "2025-04-01");
        let usage_response: CopilotUsageResponse =
            send_json(request, "GitHub Copilot usage endpoint").await?;

        snapshot_from_response_with_seat_entitlement(usage_response, seat_credit_entitlement)
    }

    /// Fetch GitHub identity for labeling a stored device-OAuth token.
    pub async fn fetch_identity_with_token(
        &self,
        token: &str,
        github_host: Option<&str>,
    ) -> Result<GitHubIdentity, ProviderError> {
        let request = self
            .client
            .get(self.api_url(github_host, GITHUB_USER_PATH))
            .header("Authorization", format!("token {}", token.trim()))
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "Win-CodexBar")
            .header("X-GitHub-Api-Version", "2022-11-28");
        send_json(request, "GitHub identity endpoint").await
    }

    /// Resolve the Copilot OAuth token from settings/legacy API key, GitHub
    /// CLI auth, or the Windows Credential Manager fallback chain.
    pub fn load_token(
        &self,
        api_key: Option<&str>,
        github_host: Option<&str>,
    ) -> Result<String, ProviderError> {
        if let Some(key) = normalize_token(api_key) {
            tracing::debug!("Using Copilot token from settings or active token account");
            return Ok(key);
        }

        if let Some(token) = load_gh_cli_token(github_host) {
            tracing::debug!("Using Copilot token from GitHub CLI auth");
            return Ok(token);
        }

        for target in CREDENTIAL_TARGETS {
            if let Some(token) = self.try_load_credential(target)
                && let Some(actual_token) = normalize_token(Some(&token))
            {
                tracing::debug!("Found Copilot token in credential target: {}", target);
                return Ok(actual_token);
            }
        }

        Err(ProviderError::NotInstalled(
            "GitHub Copilot token not found. Sign in with GitHub from Copilot settings, run 'gh auth login', or add a legacy GitHub token.".to_string(),
        ))
    }

    #[cfg(target_os = "windows")]
    fn try_load_credential(&self, target: &str) -> Option<String> {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Security::Credentials::{
            CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
        };
        use windows::core::PCWSTR;

        let target_wide: Vec<u16> = OsStr::new(target)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();

        // SAFETY: CredReadW is an FFI call that treats `target_wide` as a
        // read-only null-terminated wide string (live for the call duration)
        // and `credential` as an out-parameter; it is initialized to null and
        // only written on success, and the returned status gates all use of it.
        let result = unsafe {
            CredReadW(
                PCWSTR(target_wide.as_ptr()),
                CRED_TYPE_GENERIC,
                0,
                &mut credential,
            )
        };

        if result.is_err() {
            return None;
        }

        // SAFETY: `credential` is valid here because CredReadW succeeded (the
        // error case returned above). The CREDENTIALW and its CredentialBlob
        // buffer are API-allocated and stay live until CredFree; the blob
        // slice is bounded by CredentialBlobSize. CredFree runs on every path
        // (early blob-less return and normal path) before `credential` goes out
        // of scope, and `token` is an owned String, so no borrow outlives it.
        let token = unsafe {
            let cred = &*credential;
            if cred.CredentialBlobSize == 0 || cred.CredentialBlob.is_null() {
                CredFree(credential as *mut std::ffi::c_void);
                return None;
            }

            let blob =
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);

            let token = String::from_utf8_lossy(blob).to_string();
            CredFree(credential as *mut std::ffi::c_void);
            token
        };

        let trimmed = token.trim();
        if !trimmed.is_empty() {
            Some(trimmed.to_string())
        } else {
            None
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn try_load_credential(&self, _target: &str) -> Option<String> {
        None
    }
}

impl Default for CopilotApi {
    fn default() -> Self {
        Self::new()
    }
}

/// 401/403 mean the token is rejected; any other non-success names `endpoint`.
async fn send_json<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
    endpoint: &str,
) -> Result<T, ProviderError> {
    let response = request
        .send()
        .await
        .map_err(|e| ProviderError::Other(format!("Request failed: {}", e)))?;
    let status = response.status();
    if status == 401 || status == 403 {
        return Err(ProviderError::AuthRequired);
    }
    if !status.is_success() {
        return Err(ProviderError::Other(format!(
            "{endpoint} returned {status}"
        )));
    }
    response
        .json()
        .await
        .map_err(|e| ProviderError::Parse(e.to_string()))
}

// --- API Response Types ---

#[derive(Debug, Deserialize)]
struct CopilotUsageResponse {
    #[serde(default)]
    quota_snapshots: QuotaSnapshots,
    #[serde(default)]
    monthly_quotas: QuotaCounts,
    #[serde(default)]
    limited_user_quotas: QuotaCounts,
    #[serde(default = "unknown_plan")]
    copilot_plan: String,
    #[serde(default)]
    access_type_sku: Option<String>,
    #[serde(default)]
    token_based_billing: bool,
    #[serde(default)]
    quota_reset_date: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(transparent)]
struct QuotaSnapshots {
    entries: Map<String, Value>,
}

#[derive(Debug, Default, Deserialize)]
struct QuotaCounts {
    #[serde(default, deserialize_with = "deserialize_optional_f64")]
    completions: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_optional_f64")]
    chat: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct QuotaSnapshot {
    #[serde(default, deserialize_with = "deserialize_optional_f64")]
    entitlement: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_optional_f64")]
    remaining: Option<f64>,
    #[serde(default, deserialize_with = "deserialize_optional_f64")]
    percent_remaining: Option<f64>,
    #[serde(default)]
    quota_id: Option<String>,
    #[serde(default)]
    placeholder: bool,
    /// Absolute AI-credit consumption counter reported for token-billed seats
    /// (upstream 0.48.0 #2613: `credits_used`). Kept off the rate-window path
    /// on purpose unless a user-entered seat-credit denominator is available.
    #[serde(default, deserialize_with = "deserialize_optional_f64")]
    credits_used: Option<f64>,
}

// --- Snapshot building ---

fn snapshot_from_response_with_seat_entitlement(
    response: CopilotUsageResponse,
    seat_credit_entitlement: Option<f64>,
) -> Result<UsageSnapshot, ProviderError> {
    if response.access_type_sku.as_deref() == Some("subscription_ended") {
        return Err(ProviderError::Other(
            "Copilot subscription ended".to_string(),
        ));
    }
    let reset = response
        .quota_reset_date
        .as_deref()
        .and_then(parse_iso_date);
    let quotas = response.usable_quotas(reset);
    let credits_used = response.credits_used_counter();

    let primary_quota = quotas.premium.clone().or_else(|| quotas.first.clone());
    if primary_quota.is_none()
        && quotas.chat.is_none()
        && quotas.completions.is_none()
        && response.token_based_billing
    {
        // Token-billed seats reporting zero-entitlement quota snapshots still
        // carry their true consumption in the absolute credits counter —
        // surface it instead of blanking the seat (upstream #2613 regression).
        if let Some(credits) = credits_used {
            let mut primary = RateWindow::informational(format_credits_used(credits));
            primary.resets_at = reset;
            let mut usage =
                UsageSnapshot::new(primary).with_login_method(plan_label(&response.copilot_plan));
            append_seat_credit_window(&mut usage, credits, seat_credit_entitlement, reset);
            return Ok(usage);
        }
        return Err(ProviderError::Other(
            "Copilot Business token-based billing usage is unavailable from GitHub's current endpoint.".to_string(),
        ));
    }

    let primary = primary_quota
        .as_ref()
        .map(|quota| quota.to_rate_window(reset))
        .unwrap_or_else(|| RateWindow::informational("No Copilot quota reported"));

    let mut usage =
        UsageSnapshot::new(primary).with_login_method(plan_label(&response.copilot_plan));

    if let Some(chat) = quotas.chat
        && primary_quota
            .as_ref()
            .is_none_or(|primary| primary.kind != CopilotQuotaKind::Chat)
    {
        usage = usage.with_secondary(chat.to_rate_window(reset));
    }

    if let Some(completions) = quotas.completions
        && primary_quota
            .as_ref()
            .is_some_and(|primary| primary.kind != completions.kind)
    {
        usage = usage.with_extra_rate_window(
            "completions",
            "Completions",
            completions.to_rate_window(reset),
        );
    }

    usage.extra_rate_windows.extend(quotas.extra);

    // Absolute AI-credit consumption for token-billed seats, alongside the
    // windowed quotas when both exist (upstream attaches CopilotCreditsSnapshot
    // at snapshot level; locally an informational extra window keeps it on the
    // snapshot and exports — including diagnostics — without inventing a fake
    // quota denominator).
    if let Some(credits) = credits_used {
        usage = usage.with_extra_rate_window(
            "ai-credits",
            "AI credits",
            RateWindow::informational(format_credits_used(credits)),
        );
        append_seat_credit_window(&mut usage, credits, seat_credit_entitlement, reset);
    }

    Ok(usage)
}

fn append_seat_credit_window(
    usage: &mut UsageSnapshot,
    credits_used: f64,
    seat_credit_entitlement: Option<f64>,
    reset: Option<DateTime<Utc>>,
) {
    // The settings getter already rejects non-positive/invalid persisted
    // values; only the division can still overflow (e.g. 1e308 / 1e-308).
    let Some(entitlement) = seat_credit_entitlement.filter(|value| *value > 0.0) else {
        return;
    };
    let used_percent = (credits_used / entitlement) * 100.0;
    if !used_percent.is_finite() {
        return;
    }

    usage.extra_rate_windows.push(
        NamedRateWindow::new(
            SEAT_CREDIT_WINDOW_ID,
            "Credits used",
            RateWindow::with_details(used_percent, None, reset, None),
        )
        .with_fallback_lane(true),
    );
}

/// Render the absolute credits counter (whole numbers without decimals).
fn format_credits_used(credits: f64) -> String {
    let amount = if credits.fract() == 0.0 {
        format!("{credits:.0}")
    } else {
        format!("{credits:.2}")
    };
    format!("{amount} AI credits used")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopilotQuotaKind {
    Premium,
    Chat,
    Completions,
    Other,
}

/// Classify a quota entry by map key + quota_id (shared by window selection
/// and the credits-counter lookup).
fn classify_quota_kind(key: &str, quota_id: &str) -> CopilotQuotaKind {
    let key = key.to_ascii_lowercase();
    let id = quota_id.to_ascii_lowercase();
    if key.contains("chat") || id.contains("chat") {
        CopilotQuotaKind::Chat
    } else if key.contains("completion") || id.contains("completion") {
        CopilotQuotaKind::Completions
    } else if key.contains("premium") || id.contains("premium") || id.contains("interaction") {
        CopilotQuotaKind::Premium
    } else {
        CopilotQuotaKind::Other
    }
}

#[derive(Debug, Clone)]
struct UsableQuota {
    kind: CopilotQuotaKind,
    percent_remaining: f64,
    id: String,
    title: String,
}

impl UsableQuota {
    fn from_snapshot(key: &str, snapshot: QuotaSnapshot) -> Option<Self> {
        if snapshot.is_placeholder() {
            return None;
        }

        let percent_remaining = snapshot.percent_remaining.or_else(|| {
            let entitlement = snapshot.entitlement?;
            let remaining = snapshot.remaining?;
            if entitlement > 0.0 {
                Some(remaining / entitlement * 100.0)
            } else {
                None
            }
        })?;

        let quota_id = snapshot.quota_id.as_deref().unwrap_or_default();
        let key = key.to_ascii_lowercase();
        let kind = classify_quota_kind(&key, quota_id);

        Some(Self {
            kind,
            percent_remaining,
            id: quota_id_or_key(quota_id, &key),
            title: quota_title(quota_id, &key),
        })
    }

    fn from_limited(
        kind: CopilotQuotaKind,
        id: &str,
        title: &str,
        entitlement: Option<f64>,
        remaining: Option<f64>,
    ) -> Option<Self> {
        let entitlement = entitlement?;
        let remaining = remaining?;
        if entitlement <= 0.0 {
            return None;
        }

        Some(Self {
            kind,
            percent_remaining: remaining / entitlement * 100.0,
            id: id.to_string(),
            title: title.to_string(),
        })
    }

    fn to_rate_window(&self, reset: Option<DateTime<Utc>>) -> RateWindow {
        let used_percent = (100.0 - self.percent_remaining).max(0.0);
        let reset_description = (used_percent > 100.0).then(|| format!("{used_percent:.0}% used"));
        RateWindow {
            used_percent,
            window_minutes: None,
            resets_at: reset,
            reset_description,
            is_informational: false,
            description_is_detail: false,
            reset_regenerates: false,
            hidden_on_card: false,
            is_placeholder: false,
            usage_known: true,
            quota_limit: None,
            quota_unit: None,
        }
    }
}

#[derive(Default)]
struct UsableQuotas {
    premium: Option<UsableQuota>,
    chat: Option<UsableQuota>,
    completions: Option<UsableQuota>,
    first: Option<UsableQuota>,
    extra: Vec<NamedRateWindow>,
}

impl CopilotUsageResponse {
    /// Absolute AI-credit counter for token-billed seats (upstream 0.48.0
    /// #2593/#2613): the first snapshot carrying `credits_used`, preferring
    /// premium- then chat-classified entries — the order upstream reads them
    /// in. Zero-entitlement *placeholder* snapshots still count: the absolute
    /// counter is real consumption data even when no percentage window can
    /// render (`carriesCreditsCounter`).
    fn credits_used_counter(&self) -> Option<f64> {
        let mut chat: Option<f64> = None;
        let mut first: Option<f64> = None;
        for (key, snapshot) in self.snapshots() {
            let Some(credits) = snapshot.credits_used else {
                continue;
            };
            if !credits.is_finite() {
                continue;
            }
            match classify_quota_kind(key, snapshot.quota_id.as_deref().unwrap_or_default()) {
                CopilotQuotaKind::Premium => return Some(credits),
                CopilotQuotaKind::Chat => {
                    chat.get_or_insert(credits);
                }
                _ => {
                    first.get_or_insert(credits);
                }
            }
        }
        chat.or(first)
    }

    /// Quota snapshot entries that decode; malformed entries are skipped.
    fn snapshots(&self) -> impl Iterator<Item = (&String, QuotaSnapshot)> {
        self.quota_snapshots
            .entries
            .iter()
            .filter_map(|(key, value)| {
                serde_json::from_value::<QuotaSnapshot>(value.clone())
                    .ok()
                    .map(|snapshot| (key, snapshot))
            })
    }

    fn usable_quotas(&self, reset: Option<DateTime<Utc>>) -> UsableQuotas {
        let mut quotas = UsableQuotas::default();

        for (key, snapshot) in self.snapshots() {
            let Some(quota) = UsableQuota::from_snapshot(key, snapshot) else {
                continue;
            };
            let slot = match quota.kind {
                CopilotQuotaKind::Premium => &mut quotas.premium,
                CopilotQuotaKind::Chat => &mut quotas.chat,
                CopilotQuotaKind::Completions => &mut quotas.completions,
                CopilotQuotaKind::Other => {
                    quotas.extra.push(NamedRateWindow::new(
                        quota.id.clone(),
                        quota.title.clone(),
                        quota.to_rate_window(reset),
                    ));
                    continue;
                }
            };
            slot.get_or_insert_with(|| quota.clone());
            quotas.first.get_or_insert(quota);
        }

        let completions = UsableQuota::from_limited(
            CopilotQuotaKind::Completions,
            "completions",
            "Completions",
            self.monthly_quotas.completions,
            self.limited_user_quotas.completions,
        );
        if quotas.completions.is_none() {
            quotas.completions = completions.clone();
        }
        if quotas.premium.is_none() {
            quotas.premium = completions;
        }

        let chat = UsableQuota::from_limited(
            CopilotQuotaKind::Chat,
            "chat",
            "Chat",
            self.monthly_quotas.chat,
            self.limited_user_quotas.chat,
        );
        if quotas.chat.is_none() {
            quotas.chat = chat;
        }

        if quotas.first.is_none() {
            quotas.first = quotas
                .premium
                .clone()
                .or_else(|| quotas.chat.clone())
                .or_else(|| quotas.completions.clone());
        }

        quotas
    }
}

impl QuotaSnapshot {
    fn is_placeholder(&self) -> bool {
        if self.placeholder {
            return true;
        }

        if self.entitlement == Some(0.0) && self.remaining == Some(0.0) {
            return true;
        }

        self.entitlement.unwrap_or_default() == 0.0
            && self.remaining.unwrap_or_default() == 0.0
            && self.percent_remaining.unwrap_or_default() == 0.0
            && self.quota_id.as_deref().unwrap_or_default().is_empty()
    }
}

// --- Helper functions ---

fn github_api_url(github_host: Option<&str>, path: &str) -> String {
    let host = normalized_api_host(github_host);
    format!("https://{host}{path}")
}

fn normalized_api_host(github_host: Option<&str>) -> String {
    let host = github_host
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .unwrap_or(DEFAULT_GITHUB_HOST)
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_ascii_lowercase();

    if host == DEFAULT_GITHUB_HOST || host == "api.github.com" {
        "api.github.com".to_string()
    } else if host.starts_with("api.") {
        host
    } else {
        format!("api.{host}")
    }
}

fn normalize_token(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }

    let token = if let Some((_user, pass)) = trimmed.split_once(':') {
        pass.trim()
    } else if trimmed.to_ascii_lowercase().starts_with("bearer ") {
        trimmed[7..].trim()
    } else if trimmed.to_ascii_lowercase().starts_with("token ") {
        trimmed[6..].trim()
    } else {
        trimmed
    };

    if !token.is_empty() && token.chars().all(|c| c.is_ascii_graphic()) {
        Some(token.to_string())
    } else {
        None
    }
}

fn load_gh_cli_token(github_host: Option<&str>) -> Option<String> {
    let host = github_host
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .unwrap_or(DEFAULT_GITHUB_HOST);
    // Resolved to an absolute path: a bare `gh` would let the OS search the working directory first.
    let gh = crate::host::helper_lookup::find_helper("gh")?;
    let mut command = Command::new(gh);
    command.args(["auth", "token", "--hostname", host]);
    hide_windows_console(&mut command);
    let output = command.output().ok()?;

    if !output.status.success() {
        return None;
    }

    let token = String::from_utf8(output.stdout).ok()?;
    normalize_token(Some(&token))
}

#[cfg(windows)]
fn hide_windows_console(command: &mut Command) {
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_windows_console(_command: &mut Command) {}

fn parse_iso_date(s: &str) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }

    if let Ok(dt) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(DateTime::from_naive_utc_and_offset(
            dt.and_hms_opt(0, 0, 0)?,
            Utc,
        ));
    }

    None
}

fn plan_label(plan: &str) -> String {
    let plan = plan.trim();
    if plan.is_empty() || plan.eq_ignore_ascii_case("unknown") {
        "GitHub Copilot".to_string()
    } else {
        format!("Copilot {}", capitalize(plan))
    }
}

fn quota_id_or_key(quota_id: &str, key: &str) -> String {
    let raw = if quota_id.is_empty() { key } else { quota_id };
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

fn quota_title(quota_id: &str, key: &str) -> String {
    let raw = if quota_id.is_empty() { key } else { quota_id };
    let words: Vec<String> = raw
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(capitalize)
        .collect();
    if words.is_empty() {
        "Additional Budget".to_string()
    } else {
        words.join(" ")
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().chain(chars).collect(),
    }
}

fn unknown_plan() -> String {
    "unknown".to_string()
}

fn deserialize_optional_f64<'de, D>(deserializer: D) -> Result<Option<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| match value {
        Value::Number(number) => number.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }))
}

#[cfg(test)]
#[path = "api_tests.rs"]
mod tests;

#[cfg(test)]
mod gh_lookup_tests {
    use super::load_gh_cli_token;
    use std::ffi::OsStr;
    use std::path::Path;

    const MODE_ENV: &str = "CODEXBAR_COPILOT_GH_PROBE_MODE";
    const DONE: &str = "CODEXBAR_COPILOT_GH_PROBE_DONE";
    const HOST: &str = "ghe.example.test";

    /// A fake gh that prints token-for-<hostname>, taken from the fourth argument of
    /// "auth token --hostname <host>".
    fn plant_fake_gh(dir: &Path) {
        #[cfg(windows)]
        {
            std::fs::write(dir.join("gh.cmd"), "@echo off\r\necho token-for-%4\r\n").unwrap();
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let file = dir.join("gh");
            std::fs::write(&file, "#!/bin/sh\necho \"token-for-$4\"\n").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// Re-runs this test in a child whose PATH and working directory are set by the caller. The
    /// child sees MODE_ENV, runs its own checks, and prints DONE.
    fn run_probe_child(mode: &str, cwd: &Path, path_var: &OsStr) {
        let test_name = std::thread::current()
            .name()
            .expect("test harness names this thread")
            .to_string();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test_name, "--nocapture", "--test-threads=1"])
            .current_dir(cwd)
            .env(MODE_ENV, mode)
            .env("PATH", path_var)
            .output()
            .expect("spawn probe child");
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains(DONE),
            "probe child failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn gh_token_comes_from_an_absolute_path_dir_with_the_hostname_and_a_relative_gh_is_ignored() {
        match std::env::var(MODE_ENV).as_deref() {
            Ok("absolute") => {
                assert_eq!(
                    load_gh_cli_token(Some(HOST)).as_deref(),
                    Some("token-for-ghe.example.test"),
                    "the hostname was not forwarded to gh"
                );
                println!("{DONE}");
                return;
            }
            Ok("relative") => {
                assert_eq!(
                    load_gh_cli_token(Some(HOST)),
                    None,
                    "a relative PATH gh was run"
                );
                println!("{DONE}");
                return;
            }
            _ => {}
        }
        // The fake gh sits in an absolute PATH directory; the working directory is empty.
        let gh_dir = tempfile::tempdir().unwrap();
        plant_fake_gh(gh_dir.path());
        let empty_cwd = tempfile::tempdir().unwrap();
        run_probe_child("absolute", empty_cwd.path(), gh_dir.path().as_os_str());
        // A relative PATH entry (".") with a fake gh in the working directory must not run it.
        let relative_cwd = tempfile::tempdir().unwrap();
        plant_fake_gh(relative_cwd.path());
        run_probe_child("relative", relative_cwd.path(), OsStr::new("."));
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    /// A quota snapshot carrying only entitlement + remaining — the shape
    /// GitHub sends for a measured quota lane, with no `percentRemaining`
    /// shortcut so the percent is always derived.
    fn snapshot(entitlement: f64, remaining: f64) -> QuotaSnapshot {
        QuotaSnapshot {
            entitlement: Some(entitlement),
            remaining: Some(remaining),
            percent_remaining: None,
            quota_id: Some("premium_interactions".to_string()),
            placeholder: false,
            credits_used: None,
        }
    }

    /// The used percent the code must report: `100 - remaining/entitlement*100`
    /// floored at 0, in the same operation order as `to_rate_window`.
    fn expected_used_percent(entitlement: f64, remaining: f64) -> f64 {
        (100.0 - remaining / entitlement * 100.0).max(0.0)
    }

    fn derived_window(entitlement: f64, remaining: f64) -> RateWindow {
        UsableQuota::from_snapshot("premium_interactions", snapshot(entitlement, remaining))
            .expect("a positive entitlement with remaining is usable")
            .to_rate_window(None)
    }

    fn limited_window(entitlement: f64, remaining: f64) -> RateWindow {
        UsableQuota::from_limited(
            CopilotQuotaKind::Premium,
            "premium_interactions",
            "Premium interactions",
            Some(entitlement),
            Some(remaining),
        )
        .expect("a positive entitlement is usable")
        .to_rate_window(None)
    }

    /// Positive entitlements plus remaining values skewed negative — GitHub
    /// reports over-budget seats with `remaining < 0`.
    fn quota_amounts() -> impl Strategy<Value = (f64, f64)> {
        (
            (1u32..=100_000).prop_map(f64::from),
            prop_oneof![
                1 => (0u32..=100_000).prop_map(f64::from),
                2 => (0u32..=200_000).prop_map(|v| -f64::from(v)),
            ],
        )
    }

    proptest! {
        /// B284 (0.33.1): GitHub can report negative remaining quota on an
        /// over-budget seat; the derived used percent must stay unclamped
        /// above 100 instead of pinning to 100.
        #[test]
        fn snapshot_used_percent_is_unclamped((entitlement, remaining) in quota_amounts()) {
            let window = derived_window(entitlement, remaining);
            let expected = expected_used_percent(entitlement, remaining);
            prop_assert_eq!(
                window.used_percent,
                expected,
                "entitlement={} remaining={}",
                entitlement,
                remaining
            );
            prop_assert!(
                window.used_percent >= 0.0,
                "used percent {} < 0 for entitlement={} remaining={}",
                window.used_percent,
                entitlement,
                remaining
            );
            if expected > 100.0 {
                let description = format!("{expected:.0}% used");
                prop_assert_eq!(
                    window.reset_description.as_deref(),
                    Some(description.as_str()),
                    "entitlement={} remaining={}",
                    entitlement,
                    remaining
                );
            }
        }

        /// B284 (0.33.1): the limited-user quota lane derives its percent the
        /// same unclamped way.
        #[test]
        fn limited_quota_used_percent_is_unclamped((entitlement, remaining) in quota_amounts()) {
            let window = limited_window(entitlement, remaining);
            let expected = expected_used_percent(entitlement, remaining);
            prop_assert_eq!(
                window.used_percent,
                expected,
                "entitlement={} remaining={}",
                entitlement,
                remaining
            );
            prop_assert!(
                window.used_percent >= 0.0,
                "used percent {} < 0 for entitlement={} remaining={}",
                window.used_percent,
                entitlement,
                remaining
            );
        }

        /// B284 (0.33.1): used percent is non-increasing in remaining quota —
        /// more remaining can never read as more used.
        #[test]
        fn used_percent_non_increasing_in_remaining(
            (entitlement, a, b) in (
                (1u32..=100_000).prop_map(f64::from),
                (-200_000i64..=300_000i64).prop_map(|v| v as f64),
                (-200_000i64..=300_000i64).prop_map(|v| v as f64),
            ),
        ) {
            let (r_lo, r_hi) = (a.min(b), a.max(b));
            let lo = derived_window(entitlement, r_lo).used_percent;
            let hi = derived_window(entitlement, r_hi).used_percent;
            prop_assert!(
                lo >= hi,
                "remaining {r_lo} read {lo}% used but larger remaining {r_hi} read {hi}%"
            );
        }
    }
}
