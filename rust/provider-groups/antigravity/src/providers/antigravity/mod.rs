//! Antigravity provider implementation
//!
//! Fetches usage data from Antigravity's local language server probe
//! Uses Windows process detection to find CSRF token

mod cli_fallback;
mod cli_print_failure;
mod cli_resolution;
mod cost;
mod hub_daemon;
mod legacy_status;
mod local_history;
mod local_proto;
pub mod local_sessions;
mod local_sessions_reader;
mod local_sqlite;
mod local_step_resolver;
mod offline_reason;
mod quota_summary;
pub use quota_summary::family_quota_lanes;
mod remote;

use legacy_status::UserStatusResponse;
use offline_reason::LiveFailure;
use remote::{RemoteError, RemoteFetcher, RemoteTransport};

#[cfg(windows)]
use crate::managed_process::{ManagedProcess, ManagedProcessConfig};
use async_trait::async_trait;
#[cfg(windows)]
use futures::{StreamExt, stream};
use regex_lite::Regex;
#[cfg(windows)]
use std::ffi::OsString;
use std::future::Future;
#[cfg(windows)]
use std::path::PathBuf;
#[cfg(not(windows))]
use std::process::Command;
use std::sync::LazyLock;
#[cfg(windows)]
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, RateWindow, SourceMode,
    UsageSnapshot,
};

const AGY_NOT_FOUND_MESSAGE: &str =
    "Antigravity is not running and the signed-in agy CLI was not found.";
#[cfg(windows)]
const AGY_ATTEMPT_TIMEOUT: Duration = Duration::from_secs(25);
#[cfg(windows)]
const AGY_CLEANUP_RESERVE: Duration = Duration::from_secs(2);
#[cfg(windows)]
const AGY_PROBE_TIMEOUT: Duration = Duration::from_millis(750);
#[cfg(windows)]
const AGY_READY_POLL_INTERVAL: Duration = Duration::from_millis(250);
const GET_USER_STATUS_PATH: &str = "/exa.language_server_pb.LanguageServerService/GetUserStatus";
const QUOTA_SUMMARY_PATH: &str =
    "/exa.language_server_pb.LanguageServerService/RetrieveUserQuotaSummary";

/// Upstream `usageDecreaseTolerance` for Antigravity burndown history: a used
/// percent drop of up to this many points between readings with the same known
/// reset keeps the recorded history.
pub const USAGE_DECREASE_TOLERANCE_PERCENT: f64 =
    crate::provider_config::defaults::ANTIGRAVITY_USAGE_DECREASE_TOLERANCE_PERCENT;

/// Serialize task-owned `agy` launches so concurrent app surfaces never start
/// multiple interactive CLI servers at the same time.
#[cfg(windows)]
static MANAGED_AGY_FETCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Antigravity provider
#[derive(Default)]
pub struct AntigravityProvider;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AntigravityStrategyId {
    Local,
    Cli,
    OAuth,
    Offline,
}

impl AntigravityStrategyId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Cli => "cli",
            Self::OAuth => "oauth",
            Self::Offline => "offline",
        }
    }
}

pub fn strategy_from_source_label(source_label: &str) -> Option<AntigravityStrategyId> {
    match source_label {
        "local" => Some(AntigravityStrategyId::Local),
        "cli" => Some(AntigravityStrategyId::Cli),
        "oauth" => Some(AntigravityStrategyId::OAuth),
        "offline" => Some(AntigravityStrategyId::Offline),
        _ => None,
    }
}

/// Return a regex that matches `--<flag> <value>` or `--<flag>=<value>`.
fn flag_re(flag: &str) -> Regex {
    Regex::new(&format!("--{f}(?:\\s+|\\s*=\\s*)(\\S+)", f = flag)).expect("valid flag pattern")
}

fn flag_value<'a>(re: &Regex, line: &'a str) -> Option<&'a str> {
    re.captures(line).and_then(|c| c.get(1)).map(|m| m.as_str())
}

/// Client for the loopback language server.
///
/// SECURITY: TLS verification is disabled because the local language server
/// uses a self-signed certificate; this client only talks to 127.0.0.1. It also
/// bypasses the app-wide outbound proxy.
fn loopback_client(timeout: std::time::Duration) -> Result<reqwest::Client, ProviderError> {
    crate::core::credentialed_http_client_builder()
        .no_proxy()
        .timeout(timeout)
        .danger_accept_invalid_certs(true)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| ProviderError::Other(e.to_string()))
}

fn user_status_body() -> serde_json::Value {
    serde_json::json!({
        "metadata": {
            "ideName": "antigravity",
            "extensionName": "antigravity",
            "ideVersion": "unknown",
            "locale": "en"
        }
    })
}

/// A Connect-protocol JSON POST to the local language server.
fn local_post(
    client: &reqwest::Client,
    url: &str,
    body: &serde_json::Value,
    timeout: std::time::Duration,
) -> reqwest::RequestBuilder {
    client
        .post(url)
        .header("Content-Type", "application/json")
        .header("Connect-Protocol-Version", "1")
        .timeout(timeout)
        .json(body)
}

async fn response_bytes(response: reqwest::Response) -> Result<Vec<u8>, LiveFailure> {
    response
        .bytes()
        .await
        .map(|bytes| bytes.to_vec())
        .map_err(|e| LiveFailure::request("Failed to read response", &e))
}

/// The kind of local Antigravity process a `ProcessInfo` was derived from.
///
/// The desktop IDE/app language server authenticates local requests with a
/// `--csrf_token` flag and requires the `X-Codeium-Csrf-Token` header. The
/// `agy` CLI hosts the same language server in-process but launches it without
/// that flag and serves the quota endpoints with no CSRF header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessSource {
    /// Desktop IDE/app language server — requires a CSRF token.
    Ide,
    /// `agy` CLI language server — no CSRF token required.
    Cli,
}

/// True when `command_line` looks like the `agy` CLI language server process.
///
/// `agy.exe` (and `antigravity-cli` / `antigravity_cli`) hosts the same local
/// language server as the IDE but under a different process name and without a
/// `--csrf_token` flag. Match either the bare `agy` executable or the
/// `antigravity-cli` package name; a leading path separator prevents unrelated
/// names (e.g. `notantigravity-cli`) from matching.
fn is_agy_cli_command(command_line: &str) -> bool {
    static CLI_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(^|[\\/])(antigravity-cli|antigravity_cli)(?:"|[\s/\\]|$)"#)
            .expect("valid antigravity-cli pattern")
    });
    static AGY_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(^|[\\/])agy(\.exe)?(?:"|\s|$)"#).expect("valid agy pattern")
    });
    let lower = command_line.to_ascii_lowercase();
    CLI_PATH_RE.is_match(&lower) || AGY_RE.is_match(&lower)
}

impl AntigravityProvider {
    pub fn new() -> Self {
        Self
    }

    /// Detect running Antigravity language server and extract connection info.
    ///
    /// On Windows, enumerates processes natively via ToolHelp32 and queries
    /// matching process command lines via `NtQueryInformationProcess`
    /// (`ProcessCommandLineInformation = 60`), avoiding periodic `powershell.exe`
    /// spawns that can flash console/Windows Terminal windows (#1079).
    #[cfg(windows)]
    fn detect_process_info() -> Result<Option<ProcessInfo>, ProviderError> {
        let lines = native_antigravity_process_lines().map_err(ProviderError::NotInstalled)?;
        Ok(Self::parse_process_info(&lines, hub_daemon::find_for_pid))
    }

    #[cfg(not(windows))]
    fn detect_process_info() -> Result<Option<ProcessInfo>, ProviderError> {
        let mut cmd = Command::new(crate::updater::windows_powershell_path());
        cmd.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "Get-CimInstance Win32_Process | Where-Object { $_.Name -like '*language_server_windows*' -or $_.Name -like 'language_server.exe' -or $_.Name -eq 'agy.exe' -or $_.Name -eq 'agy' } | ForEach-Object { \"$($_.ProcessId)`t$($_.CommandLine)\" }",
        ]);
        let output = cmd
            .output()
            .map_err(|e| ProviderError::Other(format!("Failed to run PowerShell: {}", e)))?;

        if !output.status.success() {
            return Err(ProviderError::NotInstalled(
                "Failed to detect Antigravity process".to_string(),
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(Self::parse_process_info(&stdout, hub_daemon::find_for_pid))
    }

    /// `hub_lookup` resolves the hub daemon file for a tokenless desktop
    /// language server; see [`hub_daemon`].
    fn parse_process_info(
        stdout: &str,
        hub_lookup: impl Fn(u32) -> Option<hub_daemon::HubDaemon>,
    ) -> Option<ProcessInfo> {
        // Shared argument parser: handles `--flag value` and `--flag=value` forms
        let csrf_re = flag_re("csrf_token");
        let ext_csrf_re = flag_re("extension_server_csrf_token");
        let port_re = flag_re("extension_server_port");
        let https_port_re = flag_re("https_server_port");

        // Prefer desktop IDE/app matches (which carry a --csrf_token) over the
        // tokenless `agy` CLI so the CSRF-protected endpoint is used when both
        // happen to be running. Only fall back to a CLI match when no IDE match
        // is found, mirroring upstream's process-kind precedence.
        let mut cli_match: Option<ProcessInfo> = None;

        for line in stdout.lines() {
            // Line is "<pid>\t<command line>"; split off the PID prefix we added so the
            // PID can be used to enumerate the process's real listening ports below.
            let (pid, line) = match line.split_once('\t') {
                Some((p, rest)) => (p.trim().parse::<u32>().ok(), rest),
                None => (None, line),
            };

            let csrf_token = flag_value(&csrf_re, line).map(str::to_string);
            let ext_csrf_token = flag_value(&ext_csrf_re, line).map(str::to_string);
            let port = flag_value(&port_re, line)
                .and_then(|value| value.parse::<u16>().ok())
                .or_else(|| {
                    flag_value(&https_port_re, line).and_then(|value| value.parse::<u16>().ok())
                });

            // Desktop IDE/app language server: requires --csrf_token.
            if let Some(token) = csrf_token {
                return Some(ProcessInfo {
                    csrf_token: token,
                    extension_server_csrf_token: ext_csrf_token,
                    extension_port: port,
                    pid,
                    api_port: None,
                    source: ProcessSource::Ide,
                });
            }

            // Antigravity 2.x hub mode: no --csrf_token on the command line; the
            // hub publishes the token and its API port in a daemon file (#1134).
            if !is_agy_cli_command(line)
                && let Some(daemon) = pid.and_then(&hub_lookup)
            {
                return Some(ProcessInfo {
                    csrf_token: daemon.csrf_token,
                    extension_server_csrf_token: None,
                    extension_port: None,
                    pid,
                    api_port: Some(daemon.https_port),
                    source: ProcessSource::Ide,
                });
            }

            // `agy` CLI: hosts the same language server without --csrf_token.
            // Allow an empty CSRF token; the CLI's quota endpoint requires none.
            if cli_match.is_none() && is_agy_cli_command(line) {
                cli_match = Some(ProcessInfo {
                    csrf_token: String::new(),
                    extension_server_csrf_token: None,
                    extension_port: port,
                    pid,
                    api_port: None,
                    source: ProcessSource::Cli,
                });
            }
        }

        cli_match
    }

    /// Find the actual API port by probing the language server's candidate ports.
    async fn find_api_port(
        extension_port: Option<u16>,
        pid: Option<u32>,
    ) -> Result<u16, ProviderError> {
        // The language server binds a RANDOM localhost port at startup; --extension_server_port
        // is only a reference point (and belongs to a separate HTTP extension server), so the
        // real gRPC/Connect API port is not guaranteed to be within a small window above it.
        // Mirror the macOS/Linux probe (which uses `lsof`) by enumerating the language-server
        // process's own listening ports first, then fall back to a heuristic window above the
        // extension port and a few historically-seen ports. A port is confirmed only when it
        // answers the expected gRPC endpoint.
        let client = loopback_client(std::time::Duration::from_secs(2))?;

        // Ordered candidate ports: the process's real listening ports first (Windows
        // equivalent of `lsof`), then the heuristic window above the extension port, then a
        // few known ports as a last resort.
        let mut candidates: Vec<u16> = Vec::new();
        if let Some(pid) = pid
            && let Ok(ports) = Self::listening_ports_for_pid(pid)
        {
            candidates.extend(ports);
        }
        if let Some(ep) = extension_port.filter(|&p| p > 0) {
            candidates.extend((0..20u16).map(|offset| ep.saturating_add(offset)));
        }
        candidates.extend([53835, 53836, 53837, 53838, 53845, 53849]);

        let mut probed: Vec<u16> = Vec::new();
        for port in candidates {
            if probed.contains(&port) {
                continue; // probe each port at most once
            }
            probed.push(port);
            if Self::probe_api_port(&client, port).await {
                return Ok(port);
            }
        }

        Err(ProviderError::Other(
            "Could not find Antigravity API port".to_string(),
        ))
    }

    /// Probe a single candidate port. Returns true if it answers the language server's
    /// gRPC endpoint (HTTP 200 or 401).
    async fn probe_api_port(client: &reqwest::Client, port: u16) -> bool {
        let url = format!(
            "https://127.0.0.1:{}/exa.language_server_pb.LanguageServerService/GetUnleashData",
            port
        );
        match client
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Connect-Protocol-Version", "1")
            .body("{}")
            .send()
            .await
        {
            Ok(resp) => {
                let code = resp.status().as_u16();
                code == 200 || code == 401
            }
            Err(_) => false,
        }
    }

    /// Enumerate IPv4 TCP listener ports for a PID through the Windows IP Helper API.
    /// This avoids starting PowerShell inside the managed readiness poll.
    ///
    /// The owner lives in the provider-neutral
    /// [`crate::managed_process::listening_ports_for_pid`]; this binding only
    /// maps its error into the provider surface.
    #[cfg(windows)]
    fn listening_ports_for_pid(pid: u32) -> Result<Vec<u16>, ProviderError> {
        crate::managed_process::listening_ports_for_pid(pid).map_err(ProviderError::from)
    }

    /// Non-Windows platforms have no `Get-NetTCPConnection`; return an empty list by design so
    /// the caller falls back to the heuristic candidate ports.
    #[cfg(not(windows))]
    fn listening_ports_for_pid(_pid: u32) -> Result<Vec<u16>, ProviderError> {
        Ok(Vec::new())
    }

    /// Fetch user status from Antigravity API.
    ///
    /// v0.56.0: prefer the quota-summary endpoint so the 5-hour and weekly
    /// lanes can be resolved independently across model families. The legacy
    /// model-quota payload remains the compatibility fallback.
    fn with_cadence_labels(mut usage: UsageSnapshot) -> UsageSnapshot {
        if usage
            .secondary
            .as_ref()
            .is_some_and(|window| window.window_minutes == Some(7 * 24 * 60))
            && usage.secondary_label.is_none()
        {
            usage.secondary_label = Some("Weekly".to_string());
        }
        usage
    }

    async fn fetch_user_status(&self) -> Result<Option<ProviderFetchResult>, LiveFailure> {
        let process_info = tokio::task::spawn_blocking(Self::detect_process_info)
            .await
            .map_err(|error| {
                ProviderError::Other(format!(
                    "Failed to join the Antigravity process detector: {error}"
                ))
            })??;
        let Some(process_info) = process_info else {
            return Ok(None);
        };
        let api_port = match process_info.api_port {
            Some(port) => port,
            None => Self::find_api_port(process_info.extension_port, process_info.pid).await?,
        };
        self.fetch_user_status_at_port(&process_info, api_port)
            .await
            .map(Some)
    }

    async fn fetch_user_status_at_port(
        &self,
        process_info: &ProcessInfo,
        api_port: u16,
    ) -> Result<ProviderFetchResult, LiveFailure> {
        let client = loopback_client(std::time::Duration::from_secs(8))?;

        let quota_body = serde_json::json!({ "forceRefresh": true });
        match Self::fetch_local_payload(
            &client,
            process_info,
            api_port,
            QUOTA_SUMMARY_PATH,
            &quota_body,
            std::time::Duration::from_secs(4),
        )
        .await
        {
            Ok(bytes) => match quota_summary::parse_usage_snapshot(&bytes) {
                Ok(mut snapshot) => {
                    // Identity is best-effort enrichment and must not displace a
                    // successful quota-summary result.
                    if let Ok(identity_bytes) = Self::fetch_local_payload(
                        &client,
                        process_info,
                        api_port,
                        GET_USER_STATUS_PATH,
                        &user_status_body(),
                        std::time::Duration::from_secs(1),
                    )
                    .await
                        && let Ok(identity) =
                            serde_json::from_slice::<UserStatusResponse>(&identity_bytes)
                    {
                        legacy_status::apply_user_identity(&mut snapshot, &identity);
                    }
                    return Ok(Self::fetch_result(snapshot, AntigravityStrategyId::Local));
                }
                Err(error) => tracing::debug!(
                    %error,
                    "Antigravity quota summary unusable; falling back to model quotas"
                ),
            },
            Err(error) => tracing::debug!(
                %error,
                "Antigravity quota summary unavailable; falling back to model quotas"
            ),
        }

        let bytes = Self::fetch_local_payload(
            &client,
            process_info,
            api_port,
            GET_USER_STATUS_PATH,
            &user_status_body(),
            std::time::Duration::from_secs(8),
        )
        .await?;
        let response: UserStatusResponse = serde_json::from_slice(&bytes)
            .map_err(|e| ProviderError::Parse(format!("Failed to parse response: {e}")))?;
        let usage = legacy_status::parse_user_status(response)?;
        Ok(Self::fetch_result(usage, AntigravityStrategyId::Local))
    }

    pub(super) fn fetch_result(
        usage: UsageSnapshot,
        strategy: AntigravityStrategyId,
    ) -> ProviderFetchResult {
        ProviderFetchResult::new(Self::with_cadence_labels(usage), strategy.as_str())
    }

    async fn try_print_usage_fallback(&self) -> Result<Option<ProviderFetchResult>, LiveFailure> {
        cli_fallback::try_fetch(cli_resolution::locate_agy_binary()?).await
    }

    /// Start a short-lived, headless `agy` session when neither the Antigravity
    /// desktop app nor a user-owned CLI session is running. The deadline includes
    /// launch serialization, the after-lock recheck, startup, probing and cleanup.
    #[cfg(windows)]
    async fn fetch_with_managed_agy(&self) -> Result<ManagedAgyOutcome, ProviderError> {
        let deadline = Instant::now() + AGY_ATTEMPT_TIMEOUT;
        let lock_budget = deadline.saturating_duration_since(Instant::now());
        let _launch_guard = tokio::time::timeout(lock_budget, MANAGED_AGY_FETCH.lock())
            .await
            .map_err(|_| {
                ProviderError::Other(
                    "Timed out waiting for another managed agy refresh to finish".to_string(),
                )
            })?;

        // A desktop app or user-owned CLI may have appeared while this request
        // waited for the launch lock. Reuse it and never include it in our job.
        let recheck_budget = deadline.saturating_duration_since(Instant::now());
        if recheck_budget.is_zero() {
            return Err(Self::managed_agy_timeout());
        }
        match tokio::time::timeout(recheck_budget, self.fetch_user_status()).await {
            Ok(Ok(Some(usage))) => return Ok(ManagedAgyOutcome::Reused(usage)),
            Ok(Ok(None)) => {}
            Ok(Err(error)) => return Err(error.into_error()),
            Err(_) => return Err(Self::managed_agy_timeout()),
        }

        let Some(binary) = cli_resolution::locate_agy_binary()? else {
            return Ok(ManagedAgyOutcome::Missing);
        };
        if !Self::managed_launch_gate(deadline, cli_fallback::passive_probe_allowed).await? {
            return Ok(ManagedAgyOutcome::Offline);
        }
        let probe_client = loopback_client(AGY_PROBE_TIMEOUT)?;
        let config = managed_agy_config(binary);
        let mut managed = ManagedProcess::spawn(&config)?;
        let pid = managed.pid();
        let process_info = ProcessInfo {
            csrf_token: String::new(),
            extension_server_csrf_token: None,
            extension_port: None,
            pid: Some(pid),
            api_port: None,
            source: ProcessSource::Cli,
        };

        let result = async {
            let work_deadline = deadline.checked_sub(AGY_CLEANUP_RESERVE).unwrap_or(deadline);
            let mut last_error = None;
            loop {
                if let Some(status) = managed.try_wait()? {
                    return Err(ProviderError::NotInstalled(format!(
                        "agy exited before its local quota service was ready ({status}). Open Antigravity or run agy and sign in, then retry."
                    )));
                }

                match Self::listening_ports_for_pid(pid) {
                    Ok(ports) => {
                        if let Some(port) = Self::first_ready_api_port(&probe_client, ports).await {
                            let remaining = work_deadline
                                .saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                break;
                            }
                            match tokio::time::timeout(
                                remaining,
                                self.fetch_user_status_at_port(&process_info, port),
                            )
                            .await
                            {
                                Ok(Ok(usage)) => return Ok(ManagedAgyOutcome::Fetched(usage)),
                                Ok(Err(error)) if error.is_auth_required() => {
                                    return Err(ProviderError::AuthRequired);
                                }
                                Ok(Err(error)) => last_error = Some(error.into_error()),
                                Err(_) => break,
                            }
                        }
                    }
                    Err(error) => last_error = Some(error),
                }

                let remaining = work_deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                tokio::time::sleep(AGY_READY_POLL_INTERVAL.min(remaining)).await;
            }

            if let Some(error) = last_error {
                tracing::debug!(%error, "managed agy quota service did not become ready");
            }
            Err(Self::managed_agy_timeout())
        }
        .await;

        managed.shutdown(AGY_CLEANUP_RESERVE).await;
        result
    }

    /// Pre-spawn gate for a managed launch: whether the OAuth endpoint is
    /// reachable. The reachability probe may only use the time left before
    /// `AGY_CLEANUP_RESERVE`. A probe that runs past that budget reports the
    /// managed timeout rather than "offline".
    #[cfg(windows)]
    async fn managed_launch_gate<F, Fut>(deadline: Instant, probe: F) -> Result<bool, ProviderError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = bool>,
    {
        let budget = deadline
            .saturating_duration_since(Instant::now())
            .checked_sub(AGY_CLEANUP_RESERVE)
            .filter(|budget| !budget.is_zero())
            .ok_or_else(Self::managed_agy_timeout)?;
        tokio::time::timeout(budget, probe())
            .await
            .map_err(|_| Self::managed_agy_timeout())
    }

    #[cfg(windows)]
    async fn first_ready_api_port(client: &reqwest::Client, ports: Vec<u16>) -> Option<u16> {
        let mut probes = stream::iter(
            ports
                .into_iter()
                .map(|port| async move { (port, Self::probe_api_port(client, port).await) }),
        )
        .buffer_unordered(4);
        while let Some((port, ready)) = probes.next().await {
            if ready {
                return Some(port);
            }
        }
        None
    }

    #[cfg(windows)]
    fn managed_agy_timeout() -> ProviderError {
        ProviderError::Other(
            "agy started but its quota service did not become ready before the managed refresh deadline. Open Antigravity or run agy and sign in, then retry."
                .to_string(),
        )
    }

    fn offline_usage_result() -> Option<ProviderFetchResult> {
        let count = local_history::offline_conversation_count();
        if count == 0 {
            return None;
        }
        let noun = if count == 1 {
            "conversation"
        } else {
            "conversations"
        };
        let usage = UsageSnapshot::new(RateWindow::informational(format!(
            "Offline · {count} {noun}"
        )))
        .with_login_method("offline");
        Some(ProviderFetchResult::new(
            usage,
            AntigravityStrategyId::Offline.as_str(),
        ))
    }

    /// Resolve a failure to obtain live usage.
    ///
    /// A failed sign-in is actionable, so it always surfaces. Every other
    /// failure means the runtime/CLI is unavailable or inconclusive, so an
    /// available offline conversation-history snapshot is preferred over
    /// discarding it for a transient error. The offline snapshot carries the
    /// failure's fixed-text reason, never the error message.
    fn resolve_probe_failure(
        failure: impl Into<LiveFailure>,
        offline: Option<ProviderFetchResult>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let failure = failure.into();
        match offline {
            Some(result) if !failure.is_auth_required() => {
                Ok(result.with_display_detail(failure.offline_detail()))
            }
            _ => Err(failure.into_error()),
        }
    }

    /// Map a managed-lifecycle outcome onto provider policy.
    ///
    /// `Reused` means a user-owned runtime answered and the fetch stays local;
    /// `Fetched` means the task-owned CLI answered; `Missing` is a policy no-op
    /// so the caller can fall back to offline history; an error follows the
    /// same offline-preferred resolution as the local probe. This is the policy
    /// seam that the lifecycle owner deliberately does not own, so a fake
    /// lifecycle can be driven through it in tests.
    #[cfg(windows)]
    fn resolve_managed_outcome(
        outcome: Result<ManagedAgyOutcome, ProviderError>,
    ) -> Result<Option<ProviderFetchResult>, ProviderError> {
        match outcome {
            Ok(ManagedAgyOutcome::Reused(result)) => Ok(Some(result)),
            Ok(ManagedAgyOutcome::Fetched(mut result)) => {
                result.source_label = AntigravityStrategyId::Cli.as_str().to_string();
                Ok(Some(result))
            }
            Ok(ManagedAgyOutcome::Missing) => Ok(None),
            Ok(ManagedAgyOutcome::Offline) => Self::resolve_probe_failure(
                cli_fallback::oauth_unreachable(),
                Self::offline_usage_result(),
            )
            .map(Some),
            Err(error) => {
                if !matches!(error, ProviderError::AuthRequired) {
                    tracing::debug!(%error, "managed Antigravity CLI probe failed");
                }
                Self::resolve_probe_failure(error, Self::offline_usage_result()).map(Some)
            }
        }
    }

    /// Resolve the ordered fallback chain once per fetch.
    ///
    /// A successful local probe is terminal. A local probe failure is
    /// inconclusive, including the typed `AuthRequired` produced by the
    /// affected local API/CSRF path, so the structured CLI report may still
    /// recover live usage. When no local runtime was found, a managed runtime
    /// gets the first fallback attempt; its own `AuthRequired` remains
    /// terminal and never starts another CLI process.
    async fn resolve_runtime_fallback<F, Fut>(
        &self,
        local_result: Result<Option<ProviderFetchResult>, LiveFailure>,
        cli_fallback: F,
    ) -> Result<ProviderFetchResult, ProviderError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Option<ProviderFetchResult>, LiveFailure>>,
    {
        self.resolve_runtime_fallback_with_offline(
            local_result,
            cli_fallback,
            Self::offline_usage_result(),
        )
        .await
    }

    async fn resolve_runtime_fallback_with_offline<F, Fut>(
        &self,
        local_result: Result<Option<ProviderFetchResult>, LiveFailure>,
        cli_fallback: F,
        offline: Option<ProviderFetchResult>,
    ) -> Result<ProviderFetchResult, ProviderError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Option<ProviderFetchResult>, LiveFailure>>,
    {
        match self.resolve_live_runtime(local_result, cli_fallback).await {
            Ok(result) => Ok(result),
            Err(failure) => Self::resolve_probe_failure(failure, offline),
        }
    }

    /// The live local/managed/CLI chain without the offline-history step.
    async fn resolve_live_runtime<F, Fut>(
        &self,
        local_result: Result<Option<ProviderFetchResult>, LiveFailure>,
        cli_fallback: F,
    ) -> Result<ProviderFetchResult, LiveFailure>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Option<ProviderFetchResult>, LiveFailure>>,
    {
        let (mut failure, allow_managed_runtime) = match local_result {
            Ok(Some(result)) => return Ok(result),
            Ok(None) => (None, true),
            Err(error) => {
                if !error.is_auth_required() {
                    tracing::debug!(%error, "Antigravity local probe failed");
                }
                (Some(error), false)
            }
        };

        #[cfg(windows)]
        if allow_managed_runtime {
            match cli_resolution::locate_agy_binary() {
                Ok(binary) => {
                    if cli_fallback::managed_spawn_is_csrf_gated(binary).await {
                        tracing::debug!(
                            "skipping managed agy readiness wait because the local server requires CSRF"
                        );
                    } else {
                        match self.fetch_with_managed_agy().await {
                            Ok(ManagedAgyOutcome::Reused(result)) => return Ok(result),
                            Ok(ManagedAgyOutcome::Fetched(mut result)) => {
                                result.source_label =
                                    AntigravityStrategyId::Cli.as_str().to_string();
                                return Ok(result);
                            }
                            Ok(ManagedAgyOutcome::Missing) => {}
                            // The passive CLI fallback below runs the same
                            // reachability gate. End here instead of probing
                            // the endpoint a second time; the failure is the
                            // one that fallback would return.
                            Ok(ManagedAgyOutcome::Offline) => {
                                return Err(cli_fallback::oauth_unreachable());
                            }
                            Err(error) => {
                                if matches!(error, ProviderError::AuthRequired) {
                                    return Err(error.into());
                                }
                                tracing::debug!(%error, "managed Antigravity CLI probe failed");
                                failure = Some(error.into());
                            }
                        }
                    }
                }
                Err(error) => {
                    tracing::debug!(%error, "managed Antigravity CLI resolution failed");
                    failure = Some(error.into());
                }
            }
        }

        #[cfg(not(windows))]
        let _ = allow_managed_runtime;

        match cli_fallback().await {
            Ok(Some(result)) => return Ok(result),
            Ok(None) => {}
            Err(error) => {
                if !error.is_auth_required() {
                    tracing::debug!(%error, "structured Antigravity CLI fallback failed");
                }
                // A failed CLI attempt is an inconclusive runtime probe. Let
                // the same offline-history policy handle it rather than
                // returning the earlier local-probe error directly.
                failure = Some(error);
            }
        }

        Err(failure.unwrap_or_else(LiveFailure::not_running))
    }

    /// Auto-mode step between the live runtime chain and offline history.
    ///
    /// Upstream orders Antigravity's Auto pipeline local, then Google OAuth,
    /// then offline. OAuth is only attempted when credentials exist; its
    /// failure replaces the runtime failure because it is the more specific
    /// account problem once the user has saved OAuth credentials.
    async fn resolve_with_remote_fallback<T: RemoteTransport>(
        live: Result<ProviderFetchResult, LiveFailure>,
        remote: Option<&RemoteFetcher<T>>,
        offline: Option<ProviderFetchResult>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let failure = match live {
            Ok(result) => return Ok(result),
            Err(failure) => failure,
        };
        let failure = match remote.filter(|fetcher| fetcher.has_credentials()) {
            Some(fetcher) => match fetcher.fetch().await {
                Ok(usage) => return Ok(Self::fetch_result(usage, AntigravityStrategyId::OAuth)),
                Err(error) => {
                    tracing::debug!(?error, "Antigravity OAuth fallback failed");
                    LiveFailure::from(error)
                }
            },
            None => failure,
        };
        Self::resolve_probe_failure(failure, offline)
    }

    async fn fetch_local_payload(
        client: &reqwest::Client,
        process_info: &ProcessInfo,
        api_port: u16,
        path: &str,
        body: &serde_json::Value,
        timeout: std::time::Duration,
    ) -> Result<Vec<u8>, LiveFailure> {
        let url = format!("https://127.0.0.1:{api_port}{path}");
        let requires_csrf = process_info.source == ProcessSource::Ide;
        let csrf_token = process_info
            .extension_server_csrf_token
            .as_deref()
            .unwrap_or(&process_info.csrf_token);
        let mut request = local_post(client, &url, body, timeout);
        if requires_csrf {
            request = request.header("X-Codeium-Csrf-Token", csrf_token);
        }
        let response = request
            .send()
            .await
            .map_err(|e| LiveFailure::request("API request failed", &e))?;
        if response.status().is_success() {
            return response_bytes(response).await;
        }

        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        if requires_csrf && process_info.extension_server_csrf_token.is_some() {
            let retry = local_post(client, &url, body, timeout)
                .header("X-Codeium-Csrf-Token", &process_info.csrf_token)
                .send()
                .await;
            if let Ok(retry) = retry
                && retry.status().is_success()
            {
                return response_bytes(retry).await;
            }
        }

        let lower = text.to_ascii_lowercase();
        if process_info.source == ProcessSource::Cli
            && (status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
                || ["not logged", "login method", "keyring"]
                    .iter()
                    .any(|needle| lower.contains(needle)))
        {
            return Err(ProviderError::AuthRequired.into());
        }
        Err(LiveFailure::http_status(
            status.as_u16(),
            ProviderError::Other(format!("API error {status}: {text}")),
        ))
    }
}

#[async_trait]
impl Provider for AntigravityProvider {
    fn spawns_cli_child(&self) -> bool {
        true
    }

    fn automatic_metric_prioritizes_exhausted_window(&self) -> bool {
        false
    }

    fn opens_cli_login(&self, usage_source: &str) -> bool {
        usage_source == "auto"
    }

    fn launch_cli_login(&self) -> Result<(), String> {
        launch_agy_login()
    }

    fn id(&self) -> ProviderId {
        ProviderId::Antigravity
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        // `oauth` only reads the Google OAuth remote quota API. Both `auto` and
        // `cli` prefer an existing desktop/CLI language server. When neither is
        // running, start a task-owned `agy` session for this fetch only. `auto`
        // then tries saved OAuth credentials before offline history.
        if ctx.source_mode == SourceMode::OAuth {
            tracing::debug!("Fetching Antigravity usage via Google OAuth");
            let fetcher = RemoteFetcher::from_environment()?;
            return fetcher
                .fetch()
                .await
                .map(|usage| Self::fetch_result(usage, AntigravityStrategyId::OAuth))
                .map_err(RemoteError::into_provider_error);
        }

        let result: Result<ProviderFetchResult, ProviderError> = async {
            tracing::debug!("Fetching Antigravity usage via local probe");

            let local_result = self.fetch_user_status().await;
            if ctx.source_mode != SourceMode::Auto {
                return self
                    .resolve_runtime_fallback(local_result, || self.try_print_usage_fallback())
                    .await;
            }
            let live = self
                .resolve_live_runtime(local_result, || self.try_print_usage_fallback())
                .await;
            let remote = if live.is_err() {
                RemoteFetcher::from_environment()
                    .inspect_err(|error| {
                        tracing::debug!(%error, "Antigravity OAuth client unavailable");
                    })
                    .ok()
            } else {
                None
            };
            Self::resolve_with_remote_fallback(live, remote.as_ref(), Self::offline_usage_result())
                .await
        }
        .await;
        // Outer boundary: a signed-out agy becomes the sign-in message that tells
        // the user to run `agy login`.
        map_cli_signed_out(ctx.source_mode, result)
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Cli, SourceMode::OAuth]
    }

    fn supports_oauth(&self) -> bool {
        true
    }

    /// Antigravity's `NotInstalled` reports the local language-server probe
    /// finding nothing to talk to — a runtime that is not running, not a
    /// credential problem — so it surfaces as an offline runtime.
    fn error_state_kind(&self, error: &ProviderError) -> crate::core::ProviderStateKind {
        match error {
            // Only the not-running marker proves the runtime is down; a failed
            // probe (PowerShell unavailable etc.) is inconclusive, not offline.
            ProviderError::NotInstalled(msg) if msg.contains("not running") => {
                crate::core::ProviderStateKind::LocalRuntimeOffline
            }
            ProviderError::NotInstalled(_) => crate::core::ProviderStateKind::Unknown,
            _ => error.state_kind(),
        }
    }
}

struct ProcessInfo {
    csrf_token: String,
    extension_server_csrf_token: Option<String>,
    extension_port: Option<u16>,
    pid: Option<u32>,
    /// API port the process published itself (hub daemon file); skips probing.
    api_port: Option<u16>,
    /// Whether the process is the desktop IDE/app server (CSRF required) or the
    /// `agy` CLI (no CSRF). See [`ProcessSource`].
    source: ProcessSource,
}

#[cfg(windows)]
enum ManagedAgyOutcome {
    /// A user-owned desktop or CLI process appeared after the launch lock.
    Reused(ProviderFetchResult),
    /// Usage came from the short-lived process owned by this fetch.
    Fetched(ProviderFetchResult),
    /// No configured `agy` executable exists, so offline history may be used.
    Missing,
    /// The reachability gate found Google's OAuth endpoint unreachable, so
    /// `agy` was not started. The passive CLI probe uses the same gate.
    Offline,
}

/// Headless PTY session for one managed fetch. It carries the same agy
/// child environment as the CLI probes, so the session never starts agy's
/// background auto-updater.
#[cfg(windows)]
fn managed_agy_config(binary: PathBuf) -> ManagedProcessConfig {
    let mut env = cli_fallback::child_environment();
    env.push((OsString::from("TERM"), OsString::from("xterm-256color")));
    env.push((OsString::from("COLORTERM"), OsString::from("truecolor")));
    ManagedProcessConfig {
        program: binary,
        args: Vec::new(),
        env: env.into(),
        cwd: dirs::home_dir().filter(|path| path.is_dir()),
        pty_rows: 30,
        pty_cols: 120,
        label: "agy".to_string(),
    }
}

#[cfg(windows)]
fn is_antigravity_process_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("language_server_windows")
        || lower == "language_server.exe"
        || lower == "agy.exe"
        || lower == "agy"
}

#[cfg(windows)]
const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
#[cfg(windows)]
const STATUS_INFO_LENGTH_MISMATCH: i32 = i32::from_ne_bytes(0xC000_0004_u32.to_ne_bytes());
#[cfg(windows)]
const STATUS_BUFFER_TOO_SMALL: i32 = i32::from_ne_bytes(0xC000_0023_u32.to_ne_bytes());
#[cfg(windows)]
const STATUS_BUFFER_OVERFLOW: i32 = i32::from_ne_bytes(0x8000_0005_u32.to_ne_bytes());
#[cfg(windows)]
const INITIAL_COMMAND_LINE_BYTES: usize = 2048;
#[cfg(windows)]
const MAX_COMMAND_LINE_BYTES: usize = 256 * 1024;
#[cfg(windows)]
const MAX_COMMAND_LINE_ATTEMPTS: usize = 3;

/// `UNICODE_STRING` header that `NtQueryInformationProcess` writes for
/// `ProcessCommandLineInformation`. The UTF-16 data sits after it in the same buffer.
#[cfg(windows)]
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

/// One `NtQueryInformationProcess` result, reduced to what the retry loop needs.
#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
enum CommandLineStatus {
    /// The buffer now holds the header followed by the UTF-16 command line.
    Ready,
    /// The buffer was too small; `required_bytes` is the size Windows asked for.
    TooSmall { required_bytes: usize },
    /// Any other status, such as access denied or an exited process.
    Failed,
}

#[cfg(windows)]
fn command_line_status(status: i32, needed: u32) -> CommandLineStatus {
    if status == 0 {
        return CommandLineStatus::Ready;
    }
    if matches!(
        status,
        STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL | STATUS_BUFFER_OVERFLOW
    ) {
        return usize::try_from(needed).map_or(CommandLineStatus::Failed, |required_bytes| {
            CommandLineStatus::TooSmall { required_bytes }
        });
    }
    CommandLineStatus::Failed
}

/// Reads a command line through `query`, growing the buffer when Windows reports it is
/// too small. `query` fills the buffer it is given; decoding happens here.
#[cfg(windows)]
fn read_command_line_with<F>(mut query: F) -> Option<String>
where
    F: FnMut(&mut [u64]) -> CommandLineStatus,
{
    let mut byte_len = INITIAL_COMMAND_LINE_BYTES;
    for _ in 0..MAX_COMMAND_LINE_ATTEMPTS {
        // u64 words keep the buffer 8-byte aligned for the header and UTF-16 data.
        let mut buf = vec![0_u64; byte_len.div_ceil(std::mem::size_of::<u64>())];
        match query(&mut buf) {
            CommandLineStatus::Ready => return decode_command_line_buffer(&buf),
            CommandLineStatus::TooSmall { required_bytes } => {
                if required_bytes <= byte_len || required_bytes > MAX_COMMAND_LINE_BYTES {
                    return None;
                }
                byte_len = required_bytes;
            }
            CommandLineStatus::Failed => return None,
        }
    }
    None
}

/// Decodes the `UNICODE_STRING` at the start of `buf`, checking that its data lies
/// inside `buf`. An empty or out-of-bounds string yields `None`.
#[cfg(windows)]
fn decode_command_line_buffer(buf: &[u64]) -> Option<String> {
    let buf_bytes = std::mem::size_of_val(buf);
    if buf_bytes < std::mem::size_of::<UnicodeString>() {
        return None;
    }
    // SAFETY: `buf` is 8-byte aligned, at least one `UnicodeString` long, and was
    // zeroed and then written by the query before this call.
    let us = unsafe { &*buf.as_ptr().cast::<UnicodeString>() };
    if us.buffer.is_null() || us.length == 0 {
        return None;
    }
    let buf_start = buf.as_ptr() as usize;
    let buf_end = buf_start.checked_add(buf_bytes)?;
    let str_start = us.buffer as usize;
    let str_bytes = usize::from(us.length);
    let str_end = str_start.checked_add(str_bytes)?;
    if str_start < buf_start
        || str_end > buf_end
        || !str_start.is_multiple_of(2)
        || !str_bytes.is_multiple_of(2)
    {
        return None;
    }
    // SAFETY: `us.buffer` lies inside `buf` (checked above) and is 2-byte aligned,
    // and `str_bytes / 2` UTF-16 units end at or before `buf_end`.
    let units = unsafe { std::slice::from_raw_parts(us.buffer, str_bytes / 2) };
    Some(String::from_utf16_lossy(units))
}

#[cfg(windows)]
fn query_process_command_line(pid: u32) -> Option<String> {
    use std::ffi::c_void;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(
            process_handle: *mut c_void,
            process_information_class: u32,
            process_information: *mut c_void,
            process_information_length: u32,
            return_length: *mut u32,
        ) -> i32;
    }

    // SAFETY: `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION` returns a
    // unique process handle that is wrapped immediately in `OwnedHandle`. A denied or
    // exited process fails here and returns `None`, so the caller skips it.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: `raw` is a valid, unique handle owned exclusively by `handle`.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw.0) };

    read_command_line_with(|buf| {
        let Ok(alloc_bytes) = u32::try_from(std::mem::size_of_val(buf)) else {
            return CommandLineStatus::Failed;
        };
        let mut needed: u32 = 0;
        // SAFETY: `handle` is live, `buf` is writable for `alloc_bytes` bytes and
        // 8-byte aligned, and `needed` is a valid stack pointer.
        let status = unsafe {
            NtQueryInformationProcess(
                handle.as_raw_handle(),
                PROCESS_COMMAND_LINE_INFORMATION,
                buf.as_mut_ptr().cast::<c_void>(),
                alloc_bytes,
                &mut needed,
            )
        };
        command_line_status(status, needed)
    })
}

/// Formats `<pid>\t<command line>\n` for each Antigravity process that `query` can read.
/// A process that is denied, protected or already exited yields `None` and is skipped.
#[cfg(windows)]
fn format_matching_process_lines<I, Q>(processes: I, mut query: Q) -> String
where
    I: IntoIterator<Item = (u32, String)>,
    Q: FnMut(u32) -> Option<String>,
{
    let mut output = String::new();
    for (pid, name) in processes {
        if !is_antigravity_process_name(&name) {
            continue;
        }
        if let Some(cmd_line) = query(pid) {
            output.push_str(&format!("{pid}\t{cmd_line}\n"));
        }
    }
    output
}

/// Lists every running process as `(pid, exe name)` through a ToolHelp32 snapshot.
#[cfg(windows)]
fn enumerate_process_names() -> Result<Vec<(u32, String)>, String> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: a successful call returns a unique snapshot handle owned below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|error| format!("Failed to snapshot processes: {error}"))?;
    // SAFETY: `snapshot` is a valid, unique handle returned just above; `OwnedHandle`
    // closes it when dropped.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.0) };
    let handle = HANDLE(snapshot.as_raw_handle());

    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>())
            .map_err(|error| format!("Invalid process entry size: {error}"))?,
        ..Default::default()
    };

    let mut processes = Vec::new();
    // SAFETY: `handle` is live and `entry.dwSize` matches `PROCESSENTRY32W`.
    match unsafe { Process32FirstW(handle, &mut entry) } {
        Ok(()) => {}
        Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(processes),
        Err(error) => return Err(format!("Failed to enumerate processes: {error}")),
    }

    loop {
        let len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        processes.push((entry.th32ProcessID, name));
        // SAFETY: `entry` is valid for the next snapshot entry.
        match unsafe { Process32NextW(handle, &mut entry) } {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
            Err(error) => return Err(format!("Failed to enumerate processes: {error}")),
        }
    }

    Ok(processes)
}

#[cfg(windows)]
fn native_antigravity_process_lines() -> Result<String, String> {
    let processes = enumerate_process_names()?;
    Ok(format_matching_process_lines(
        processes,
        query_process_command_line,
    ))
}

#[cfg(all(test, windows))]
mod native_process_tests {
    use super::{
        CommandLineStatus, INITIAL_COMMAND_LINE_BYTES, MAX_COMMAND_LINE_BYTES,
        STATUS_BUFFER_OVERFLOW, STATUS_BUFFER_TOO_SMALL, UnicodeString, command_line_status,
        decode_command_line_buffer, format_matching_process_lines, is_antigravity_process_name,
        native_antigravity_process_lines, query_process_command_line, read_command_line_with,
    };
    use std::process::{Command, Stdio};

    const STATUS_ACCESS_DENIED: i32 = i32::from_ne_bytes(0xC000_0022_u32.to_ne_bytes());

    /// Writes `text` the way `NtQueryInformationProcess` lays it out: a `UNICODE_STRING`
    /// header followed by UTF-16 data. The caller guarantees `buf` is large enough.
    fn write_unicode_string(buf: &mut [u64], text: &str) {
        let units: Vec<u16> = text.encode_utf16().collect();
        let header = std::mem::size_of::<UnicodeString>();
        let data_bytes = units.len() * 2;
        assert!(
            header + data_bytes <= buf.len() * 8,
            "fake buffer too small"
        );
        let base = buf.as_mut_ptr();
        let length = u16::try_from(data_bytes).expect("sample fits in a UNICODE_STRING");
        // SAFETY: the assert above keeps every write inside `buf`. `header` is a
        // multiple of 8, so the UTF-16 data is 2-byte aligned inside the u64 storage.
        unsafe {
            let data = base.cast::<u8>().add(header).cast::<u16>();
            std::ptr::copy_nonoverlapping(units.as_ptr(), data, units.len());
            base.cast::<UnicodeString>().write(UnicodeString {
                length,
                maximum_length: length,
                buffer: data.cast_const(),
            });
        }
    }

    /// Simulates `NtQueryInformationProcess` for `text`: reports `TooSmall` until the
    /// buffer can hold the header and data, then writes them and reports success.
    fn fake_nt_query(text: &str) -> impl FnMut(&mut [u64]) -> CommandLineStatus + '_ {
        let needed = std::mem::size_of::<UnicodeString>() + text.encode_utf16().count() * 2;
        move |buf| {
            if buf.len() * 8 < needed {
                return CommandLineStatus::TooSmall {
                    required_bytes: needed,
                };
            }
            write_unicode_string(buf, text);
            CommandLineStatus::Ready
        }
    }

    fn decode_sample(text: &str) -> Option<String> {
        read_command_line_with(fake_nt_query(text))
    }

    #[test]
    fn antigravity_process_name_filter_matches_expected_binaries() {
        assert!(is_antigravity_process_name("language_server.exe"));
        assert!(is_antigravity_process_name(
            "LANGUAGE_SERVER_WINDOWS_X64.EXE"
        ));
        assert!(is_antigravity_process_name("agy.exe"));
        assert!(is_antigravity_process_name("agy"));
        assert!(!is_antigravity_process_name("powershell.exe"));
        assert!(!is_antigravity_process_name("notagy.exe"));
    }

    #[test]
    fn fixed_utf16_samples_decode_to_exact_command_lines() {
        let samples = [
            (
                "C:\\Program Files\\Antigravity\\language_server_windows_x64.exe --csrf_token abc123 --extension_server_port 4242",
                "C:\\Program Files\\Antigravity\\language_server_windows_x64.exe --csrf_token abc123 --extension_server_port 4242",
            ),
            (
                "\"C:\\Users\\Zo\u{eb}\\AppData\\Local\\Programs\\agy\\agy.exe\" --csrf_token tok-\u{1F600} --https_server_port 9443",
                "\"C:\\Users\\Zo\u{eb}\\AppData\\Local\\Programs\\agy\\agy.exe\" --csrf_token tok-\u{1F600} --https_server_port 9443",
            ),
            ("agy", "agy"),
        ];
        for (input, expected) in samples {
            assert_eq!(
                decode_sample(input).as_deref(),
                Some(expected),
                "sample {input:?}"
            );
        }
    }

    #[test]
    fn empty_command_line_decodes_to_none() {
        assert_eq!(decode_sample(""), None);
    }

    #[test]
    fn command_line_read_retries_after_too_small_then_succeeds() {
        let text = format!("agy --csrf_token t {}", "a".repeat(3000));
        let mut fake = fake_nt_query(&text);
        let mut buffer_sizes = Vec::new();
        let decoded = read_command_line_with(|buf| {
            buffer_sizes.push(buf.len() * 8);
            fake(buf)
        });
        assert_eq!(decoded.as_deref(), Some(text.as_str()));
        assert_eq!(
            buffer_sizes.len(),
            2,
            "one too-small read, then one success"
        );
        assert_eq!(buffer_sizes[0], INITIAL_COMMAND_LINE_BYTES);
        assert!(buffer_sizes[1] >= text.encode_utf16().count() * 2 + 16);
    }

    #[test]
    fn command_line_read_gives_up_on_implausible_size_requests() {
        assert_eq!(
            read_command_line_with(|_| CommandLineStatus::TooSmall {
                required_bytes: MAX_COMMAND_LINE_BYTES + 1,
            }),
            None
        );
        assert_eq!(
            read_command_line_with(|_| CommandLineStatus::TooSmall {
                required_bytes: INITIAL_COMMAND_LINE_BYTES,
            }),
            None
        );
    }

    #[test]
    fn failed_query_status_is_skipped_not_fatal() {
        assert_eq!(read_command_line_with(|_| CommandLineStatus::Failed), None);
        assert_eq!(
            command_line_status(STATUS_ACCESS_DENIED, 0),
            CommandLineStatus::Failed
        );
        assert_eq!(
            command_line_status(STATUS_BUFFER_TOO_SMALL, 4096),
            CommandLineStatus::TooSmall {
                required_bytes: 4096
            }
        );
        assert_eq!(
            command_line_status(STATUS_BUFFER_OVERFLOW, 300),
            CommandLineStatus::TooSmall {
                required_bytes: 300
            }
        );
        assert_eq!(command_line_status(0, 0), CommandLineStatus::Ready);
    }

    #[test]
    fn decode_rejects_data_outside_the_buffer() {
        let mut buf = vec![0_u64; 4];
        write_unicode_string(&mut buf, "agy");
        // Point the header far outside the buffer; decoding must refuse it.
        let header = buf.as_mut_ptr().cast::<UnicodeString>();
        // SAFETY: `header` points at the first 16 bytes of `buf`, which hold the header just written.
        unsafe { (*header).buffer = 0x1000 as *const u16 };
        assert_eq!(decode_command_line_buffer(&buf), None);
    }

    #[test]
    fn denied_or_exited_matching_processes_are_skipped_not_fatal() {
        let processes = vec![
            (10, "explorer.exe".to_string()),
            (20, "language_server_windows_x64.exe".to_string()),
            (30, "agy.exe".to_string()),
            (40, "agy.exe".to_string()),
        ];
        let output = format_matching_process_lines(processes, |pid| match pid {
            10 => panic!("non-matching process must not be queried"),
            20 => Some(
                "language_server_windows_x64.exe --csrf_token t --extension_server_port 4242"
                    .to_string(),
            ),
            30 => None,
            40 => Some("agy chat".to_string()),
            other => panic!("unexpected pid {other}"),
        });
        assert_eq!(
            output,
            "20\tlanguage_server_windows_x64.exe --csrf_token t --extension_server_port 4242\n40\tagy chat\n"
        );
    }

    #[test]
    fn real_query_on_pid_zero_is_denied_and_skipped() {
        assert_eq!(query_process_command_line(0), None);
    }

    #[test]
    fn native_query_reads_current_process_command_line() {
        let cmdline =
            query_process_command_line(std::process::id()).expect("current process command line");
        assert!(!cmdline.trim().is_empty());
    }

    #[test]
    fn native_query_reads_spawned_child_command_line() {
        let mut child = Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn ping child");
        let read = query_process_command_line(child.id());
        child.kill().expect("kill ping child");
        child.wait().expect("reap ping child");
        // Rust quotes argv[0] on Windows, so the OS-recorded line keeps the quotes.
        assert_eq!(read.as_deref(), Some("\"ping\" -n 30 127.0.0.1"));
    }

    #[test]
    fn native_process_enumeration_succeeds_on_this_machine() {
        assert!(native_antigravity_process_lines().is_ok());
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

/// Sign-in message for a signed-out agy CLI. It rides on
/// `ProviderError::SignInRequired`, so it is shown as is and `codexbar usage`
/// can still answer from the app's usage cache.
const CLI_SIGNED_OUT_MESSAGE: &str =
    "Antigravity CLI is signed out. Run agy login in a terminal, then refresh.";
const AGY_LOGIN_INSTALL_MESSAGE: &str =
    "Install or update the Antigravity CLI to agy v1.5.22 or later.";
const AGY_LOGIN_LAUNCH_MESSAGE: &str = "Run agy login in your terminal, then refresh CodexBar.";

/// Map a non-OAuth `AuthRequired` to the CLI sign-in message. OAuth keeps its
/// own auth error, and every other result passes through unchanged.
fn map_cli_signed_out<T>(
    source_mode: SourceMode,
    result: Result<T, ProviderError>,
) -> Result<T, ProviderError> {
    match result {
        Err(ProviderError::AuthRequired) if source_mode != SourceMode::OAuth => Err(
            ProviderError::SignInRequired(CLI_SIGNED_OUT_MESSAGE.to_string()),
        ),
        other => other,
    }
}

/// Accept only an absolute path with no control characters before it reaches
/// the console launcher.
fn checked_login_binary(path: std::path::PathBuf) -> Result<std::path::PathBuf, String> {
    let has_control = path.to_string_lossy().chars().any(char::is_control);
    if !path.is_absolute() || has_control {
        return Err(AGY_LOGIN_INSTALL_MESSAGE.to_string());
    }
    Ok(path)
}

/// Start `agy login` in a visible console so the user can sign in.
///
/// Returning `Ok` only means the console started. It is not sign-in success:
/// the user finishes the login in that console, and the next refresh reads the
/// CLI's real state.
pub fn launch_agy_login() -> Result<(), String> {
    let binary = match cli_resolution::locate_agy_binary() {
        Ok(Some(path)) => checked_login_binary(path)?,
        Ok(None) | Err(_) => return Err(AGY_LOGIN_INSTALL_MESSAGE.to_string()),
    };
    let home = dirs::home_dir().ok_or_else(|| AGY_LOGIN_LAUNCH_MESSAGE.to_string())?;
    crate::host::console_launch::spawn_visible_console(&binary, &["login".to_string()], &home)
        .map_err(|_| AGY_LOGIN_LAUNCH_MESSAGE.to_string())
}

#[cfg(test)]
mod login_launch_tests {
    use super::*;

    #[test]
    fn auth_required_maps_to_the_cli_sign_in_message_outside_oauth() {
        for source in [SourceMode::Auto, SourceMode::Cli] {
            match map_cli_signed_out::<()>(source, Err(ProviderError::AuthRequired)) {
                Err(error) => {
                    assert_eq!(error.to_string(), CLI_SIGNED_OUT_MESSAGE);
                    assert!(
                        crate::cli_usage_cache::is_credential_access_failure(&error),
                        "`codexbar usage` must still fall back to the app's cached usage"
                    );
                }
                Ok(()) => panic!("AuthRequired should map to the CLI sign-in message"),
            }
        }
    }

    #[test]
    fn oauth_and_other_results_pass_through_unchanged() {
        assert!(matches!(
            map_cli_signed_out::<()>(SourceMode::OAuth, Err(ProviderError::AuthRequired)),
            Err(ProviderError::AuthRequired)
        ));
        assert!(matches!(
            map_cli_signed_out::<()>(
                SourceMode::Cli,
                Err(ProviderError::Parse("bad".to_string()))
            ),
            Err(ProviderError::Parse(_))
        ));
        assert!(matches!(
            map_cli_signed_out::<u8>(SourceMode::Cli, Ok(7)),
            Ok(7)
        ));
    }

    #[test]
    fn login_binary_must_be_absolute_without_control_characters() {
        let absolute = std::env::temp_dir().join("agy");
        assert_eq!(checked_login_binary(absolute.clone()), Ok(absolute));
        for rejected in ["agy", "bin/agy", "/opt/agy\n", "/opt/agy\u{7}"] {
            assert!(
                checked_login_binary(std::path::PathBuf::from(rejected)).is_err(),
                "{rejected:?} must be rejected"
            );
        }
    }
}
