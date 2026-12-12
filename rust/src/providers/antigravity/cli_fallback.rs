use std::collections::HashMap;
use std::ffi::OsString;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command as AsyncCommand;
use uuid::Uuid;

use super::AntigravityProvider;
use super::cli_print_failure::{CliPrintFailure, ExitClassification, classify_exit};
use super::offline_reason::LiveFailure;
use super::quota_summary;
use crate::core::{ProviderError, ProviderFetchResult};
#[cfg(windows)]
use crate::managed_process::ProcessJob;

const REPORT_TIMEOUT: Duration = Duration::from_secs(90);
const REPORT_TOO_LARGE: &str = "Antigravity CLI usage report is too large";
const VERSION_ARGS: [&str; 1] = ["--version"];
const VERSION_TIMEOUT: Duration = Duration::from_secs(3);
const VERSION_TOO_LARGE: &str = "Antigravity CLI version output is too large";
const USAGE_ARGS: [&str; 6] = [
    "-p",
    "/usage",
    "--output-format",
    "json",
    "--print-timeout",
    "90s",
];
const REPORT_MAX_OUTPUT_BYTES: usize = 1_048_576;
const WORKDIR_CREATE_ATTEMPTS: usize = 8;
const OAUTH_CREDENTIALS_ENV: &str = "ANTIGRAVITY_OAUTH_CREDENTIALS_JSON";
const DISABLE_AUTO_UPDATE_ENV: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";
const BROWSER_ENV: &str = "BROWSER";
const OAUTH_REACHABILITY_HOST: &str = "oauth2.googleapis.com";
const OAUTH_REACHABILITY_PORT: u16 = 443;
const OAUTH_REACHABILITY_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug)]
struct PrivateWorkdir {
    path: PathBuf,
}

impl PrivateWorkdir {
    fn create() -> Result<Self, ProviderError> {
        let temp_root = std::env::temp_dir();
        for _ in 0..WORKDIR_CREATE_ATTEMPTS {
            let path = temp_root.join(format!(
                "codexbar-agy-{}-{}",
                std::process::id(),
                Uuid::new_v4()
            ));
            match std::fs::create_dir(&path) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;

                        if std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                            .is_err()
                        {
                            drop(std::fs::remove_dir(&path));
                            return Err(ProviderError::Other(
                                "Failed to prepare Antigravity CLI working directory".into(),
                            ));
                        }
                    }
                    return Ok(Self { path });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }
        }

        Err(ProviderError::Other(
            "Failed to prepare Antigravity CLI working directory".into(),
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for PrivateWorkdir {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.path));
    }
}

#[derive(Debug, PartialEq, Eq)]
struct BoundedOutput {
    bytes: Vec<u8>,
    exceeded_limit: bool,
}

/// Read a child output stream incrementally, retaining only the configured
/// prefix while continuing to drain the pipe so the child cannot block on a
/// full pipe buffer.
async fn read_output_limited<R>(mut reader: R, max_bytes: usize) -> std::io::Result<BoundedOutput>
where
    R: AsyncRead + Unpin,
{
    let mut bytes = Vec::with_capacity(max_bytes.min(8192));
    let mut chunk = [0_u8; 8192];
    let mut exceeded_limit = false;

    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }

        let remaining = max_bytes.saturating_sub(bytes.len());
        let retained = remaining.min(read);
        bytes.extend_from_slice(&chunk[..retained]);
        if retained < read {
            exceeded_limit = true;
        }
    }

    Ok(BoundedOutput {
        bytes,
        exceeded_limit,
    })
}

pub(super) async fn try_fetch(
    binary: Option<PathBuf>,
) -> Result<Option<ProviderFetchResult>, LiveFailure> {
    let Some(binary) = binary else {
        return Ok(None);
    };
    match fetch_print_usage(&binary).await {
        Ok(usage) => Ok(Some(usage)),
        Err(error) => {
            tracing::debug!(%error, "Antigravity structured CLI usage report unavailable");
            Err(error)
        }
    }
}

/// Newer `agy` releases require a CSRF token for the local server started by
/// the CLI. CodexBar cannot obtain that token from a managed process, so let
/// the caller skip its readiness wait and continue to the print report.
pub(super) async fn managed_spawn_is_csrf_gated(binary: Option<PathBuf>) -> bool {
    let Some(binary) = binary else {
        return false;
    };
    agy_version(&binary, VERSION_TIMEOUT)
        .await
        .is_ok_and(|version| is_csrf_gated_version(&version))
}

/// Identity of an `agy` executable for the version cache: the path plus the
/// file's modified time and length, so a replaced or upgraded binary misses.
#[derive(PartialEq, Eq, Hash)]
struct AgyVersionKey {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
}

fn agy_version_key(binary: &Path) -> Option<AgyVersionKey> {
    let metadata = std::fs::metadata(binary).ok()?;
    Some(AgyVersionKey {
        path: binary.to_path_buf(),
        modified: metadata.modified().ok()?,
        len: metadata.len(),
    })
}

fn agy_version_cache() -> &'static Mutex<HashMap<AgyVersionKey, String>> {
    static CACHE: OnceLock<Mutex<HashMap<AgyVersionKey, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cached_agy_version(binary: &Path) -> Option<String> {
    let key = agy_version_key(binary)?;
    agy_version_cache().lock().ok()?.get(&key).cloned()
}

fn store_agy_version(key: AgyVersionKey, version: &str) {
    if let Ok(mut cache) = agy_version_cache().lock() {
        cache.insert(key, version.to_string());
    }
}

/// `agy --version` output, trimmed. Every `agy` invocation boots a full
/// language server, so a resolved version is cached per executable: the CSRF
/// gate and the print report share one spawn, and an unchanged binary keeps
/// its version across refreshes. Only a parseable version is stored; failures,
/// timeouts and unparseable output are retried on the next lookup, as is a
/// version whose binary was replaced while the probe ran.
async fn agy_version(binary: &Path, timeout: Duration) -> Result<String, LiveFailure> {
    if let Some(version) = cached_agy_version(binary) {
        return Ok(version);
    }
    // The probe can span an `agy` upgrade; the version then belongs to the
    // old binary, so it may be stored only under the identity that existed on
    // both sides of the probe.
    let key = agy_version_key(binary);
    let version = run_cli_command(binary, &VERSION_ARGS, timeout, VERSION_TOO_LARGE).await?;
    let version = String::from_utf8_lossy(&version).trim().to_string();
    if parse_version(&version).is_some()
        && let Some(key) = key
        && agy_version_key(binary).as_ref() == Some(&key)
    {
        store_agy_version(key, &version);
    }
    Ok(version)
}

/// Verify that Google's OAuth token endpoint is reachable before running a
/// passive `agy` CLI probe. When offline or DNS is unavailable, `agy` treats
/// the silent token refresh network error as unauthenticated in print mode and
/// opens an interactive browser OAuth tab on every refresh tick (#1096 /
/// upstream steipete/CodexBar#4441).
pub(super) async fn oauth_endpoint_reachable() -> bool {
    tcp_endpoint_reachable(
        OAUTH_REACHABILITY_HOST,
        OAUTH_REACHABILITY_PORT,
        OAUTH_REACHABILITY_TIMEOUT,
    )
    .await
}

/// Whether any address `host` resolves to accepts a TCP connection within
/// `timeout`, which bounds the lookup and the connects together. The addresses
/// are tried at once rather than in turn, so one stalled address (say, an IPv6
/// route that drops packets) cannot use up the budget of a working one.
async fn tcp_endpoint_reachable(host: &str, port: u16, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    let Ok(Ok(addresses)) =
        tokio::time::timeout_at(deadline, tokio::net::lookup_host((host, port))).await
    else {
        return false;
    };
    any_address_connects(addresses, deadline, |address| async move {
        tokio::net::TcpStream::connect(address).await.is_ok()
    })
    .await
}

/// Runs `connect` for every address at once, each bounded by `deadline`, and
/// reports whether any of them succeeded.
async fn any_address_connects<C, Fut>(
    addresses: impl IntoIterator<Item = std::net::SocketAddr>,
    deadline: tokio::time::Instant,
    connect: C,
) -> bool
where
    C: Fn(std::net::SocketAddr) -> Fut,
    Fut: std::future::Future<Output = bool> + Send + 'static,
{
    let mut attempts = tokio::task::JoinSet::new();
    for address in addresses {
        let attempt = connect(address);
        attempts.spawn(async move {
            tokio::time::timeout_at(deadline, attempt)
                .await
                .unwrap_or(false)
        });
    }
    while let Some(attempt) = attempts.join_next().await {
        if attempt.unwrap_or(false) {
            // Dropping the set aborts the attempts still in flight.
            return true;
        }
    }
    false
}

/// Environment variables that route agy's traffic through a proxy. Both cases
/// are checked. ALL_PROXY is included fail-open: a false match only keeps the
/// behaviour from before the gate existed.
const PROXY_ENV_VARS: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// Whether agy will inherit a proxy. Both spawn paths pass the inherited
/// environment through (only the OAuth credentials variable is removed), so this
/// reads what agy sees. A direct TCP connect cannot reach a proxy-only route,
/// which is why a configured proxy skips the gate. CodexBar's own Settings
/// proxy is not counted: it configures CodexBar's reqwest clients only and is
/// never exported to agy. The Windows system proxy is not counted either: Go's
/// net/http reads these environment variables and does not consult WinINET or
/// WinHTTP.
fn proxy_env_configured(lookup: impl Fn(&str) -> Option<OsString>) -> bool {
    PROXY_ENV_VARS
        .iter()
        .any(|name| lookup(name).is_some_and(|value| !value.is_empty()))
}

/// Whether a passive or managed agy launch may start. A configured proxy skips
/// the direct reachability probe and keeps the previous behaviour.
pub(super) async fn passive_probe_allowed() -> bool {
    passive_probe_allowed_with(
        |name: &str| std::env::var_os(name),
        oauth_endpoint_reachable,
    )
    .await
}

async fn passive_probe_allowed_with<F, Fut>(
    lookup: impl Fn(&str) -> Option<OsString>,
    reachable: F,
) -> bool
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    if proxy_env_configured(lookup) {
        return true;
    }
    reachable().await
}

/// The failure a refresh reports when the reachability gate refuses an agy
/// launch. The managed path returns it directly so the passive probe, which
/// runs the same gate, does not probe a second time.
pub(super) fn oauth_unreachable() -> LiveFailure {
    LiveFailure::cannot_connect(
        "Antigravity OAuth endpoint unreachable; skipping passive agy CLI probe",
    )
}

async fn fetch_print_usage(binary: &Path) -> Result<ProviderFetchResult, LiveFailure> {
    fetch_print_usage_if_reachable(binary, VERSION_TIMEOUT, passive_probe_allowed().await).await
}

async fn fetch_print_usage_if_reachable(
    binary: &Path,
    version_timeout: Duration,
    probe_allowed: bool,
) -> Result<ProviderFetchResult, LiveFailure> {
    if !probe_allowed {
        return Err(oauth_unreachable());
    }
    fetch_print_usage_with_version_timeout(binary, version_timeout).await
}

async fn fetch_print_usage_with_version_timeout(
    binary: &Path,
    version_timeout: Duration,
) -> Result<ProviderFetchResult, LiveFailure> {
    if !is_supported_version(&agy_version(binary, version_timeout).await?) {
        return Err(ProviderError::Parse(
            "Antigravity CLI usage reports require agy 1.1.11 or later".into(),
        )
        .into());
    }

    let output = run_cli_command(binary, &USAGE_ARGS, REPORT_TIMEOUT, REPORT_TOO_LARGE).await?;
    let usage = quota_summary::parse_cli_usage_report(&output)?;
    Ok(AntigravityProvider::fetch_result(
        usage,
        super::AntigravityStrategyId::Cli,
    ))
}

/// Environment overrides shared by every CodexBar-owned `agy` child: version
/// checks, print usage and the managed session. Passive probes must not start
/// agy's background auto-updater, even when the inherited environment sets it
/// to `false`. agy ignores `1`, so the lowercase `true` is required. Setting
/// `BROWSER=false` also provides defense-in-depth against browser launches.
pub(super) fn child_environment() -> Vec<(OsString, OsString)> {
    vec![
        (
            OsString::from(DISABLE_AUTO_UPDATE_ENV),
            OsString::from("true"),
        ),
        (OsString::from(BROWSER_ENV), OsString::from("false")),
    ]
}

fn prepare_command(binary: &Path, args: &[&str], working_dir: &Path) -> AsyncCommand {
    let mut command = AsyncCommand::new(binary);
    command
        .args(args)
        .current_dir(working_dir)
        .env_remove(OAUTH_CREDENTIALS_ENV)
        .envs(child_environment())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        // Captured only to classify a failed run; never logged or displayed.
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.as_std_mut().creation_flags(0x0800_0000);
    command
}

/// Kill-on-close job for one probe. Dropping it (success, error or timeout)
/// terminates the probe's whole process tree, not only the direct child that
/// `kill_on_drop` reaches; `agy` starts MCP server descendants that would
/// otherwise outlive the probe.
#[cfg(windows)]
type ProbeJob = ProcessJob;
#[cfg(not(windows))]
type ProbeJob = ();

/// Spawn the probe and place it in its own job. Only this probe's process tree
/// is ever in the job, so unrelated `agy` processes are never touched.
fn spawn_contained(
    command: &mut AsyncCommand,
) -> Result<(tokio::process::Child, Option<ProbeJob>), LiveFailure> {
    let child = command
        .spawn()
        .map_err(|error| LiveFailure::cli_report(CliPrintFailure::from_spawn_error(&error)))?;
    let job = contain_child(&child);
    Ok((child, job))
}

#[cfg(windows)]
fn contain_child(child: &tokio::process::Child) -> Option<ProbeJob> {
    let Some(handle) = child.raw_handle() else {
        tracing::warn!("Antigravity CLI probe exited before it could be job-contained");
        return None;
    };
    ProcessJob::create("agy-probe")
        .and_then(|job| job.contain(handle).map(|()| job))
        .inspect_err(|error| {
            tracing::warn!(%error, "Antigravity CLI probe could not be job-contained");
        })
        .ok()
}

#[cfg(not(windows))]
fn contain_child(_child: &tokio::process::Child) -> Option<ProbeJob> {
    None
}

async fn run_cli_command(
    binary: &Path,
    args: &[&str],
    timeout: Duration,
    too_large: &'static str,
) -> Result<Vec<u8>, LiveFailure> {
    let working_dir = PrivateWorkdir::create()?;
    let mut command = prepare_command(binary, args, working_dir.path());

    let (mut child, _containment) = spawn_contained(&mut command)?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(report_failed());
    };

    let (stdout, stderr, status) = tokio::time::timeout(timeout, async {
        tokio::join!(
            read_output_limited(stdout, REPORT_MAX_OUTPUT_BYTES),
            read_output_limited(stderr, REPORT_MAX_OUTPUT_BYTES),
            child.wait()
        )
    })
    .await
    .map_err(|_| LiveFailure::from(ProviderError::Timeout))?;
    let (Ok(stdout), Ok(stderr), Ok(status)) = (stdout, stderr, status) else {
        return Err(report_failed());
    };
    finish_run(stdout, stderr, status.code(), too_large)
}

fn report_failed() -> LiveFailure {
    ProviderError::Other("Antigravity CLI usage report failed".into()).into()
}

/// Map a finished `agy` run onto the probe policy. Like upstream
/// `SubprocessRunner`, oversized output on either stream is rejected before
/// the exit status is considered. stderr only feeds the fixed classification.
fn finish_run(
    stdout: BoundedOutput,
    stderr: BoundedOutput,
    exit_code: Option<i32>,
    too_large: &'static str,
) -> Result<Vec<u8>, LiveFailure> {
    if stdout.exceeded_limit || stderr.exceeded_limit {
        return Err(ProviderError::Parse(too_large.into()).into());
    }
    if exit_code == Some(0) {
        return Ok(stdout.bytes);
    }
    match classify_exit(exit_code.unwrap_or(-1), &stderr.bytes) {
        // A signed-out CLI stays a terminal, actionable sign-in error on
        // Windows instead of being hidden behind offline history.
        ExitClassification::SignedOut => Err(ProviderError::AuthRequired.into()),
        ExitClassification::Failed(failure) => Err(LiveFailure::cli_report(failure)),
    }
}

fn is_supported_version(version: &str) -> bool {
    parse_version(version).is_some_and(|version| version >= (1, 1, 11))
}

fn is_csrf_gated_version(version: &str) -> bool {
    parse_version(version).is_some_and(|version| version >= (1, 2, 2))
}

fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let parts: Vec<_> = version.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    Some((
        parts[0].parse().ok()?,
        parts[1].parse().ok()?,
        parts[2].parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::super::cli_print_failure::ExitReason;
    use super::super::offline_reason::LiveFailureReason;
    use super::*;

    #[test]
    fn structured_cli_report_requires_a_supported_semver_version() {
        assert!(is_supported_version("1.1.11"));
        assert!(is_supported_version("1.2.2"));
        assert!(is_supported_version("2.0.0"));
        assert!(!is_supported_version("1.1.10"));
        assert!(!is_supported_version("1.2.2-preview"));
        assert!(!is_supported_version("+1.2.2"));
        assert!(!is_supported_version("1.2.2.3"));
        assert!(!is_supported_version(""));
    }

    #[test]
    fn managed_spawn_is_skipped_only_for_known_csrf_gated_versions() {
        assert!(!is_csrf_gated_version("1.2.1"));
        assert!(is_csrf_gated_version("1.2.2"));
        assert!(is_csrf_gated_version("1.10.0"));
        assert!(is_csrf_gated_version("2.0.0"));
        assert!(!is_csrf_gated_version("1.2.2-preview"));
        assert!(!is_csrf_gated_version(""));
    }

    #[test]
    fn version_cache_is_keyed_by_path_and_file_metadata() {
        let dir = tempfile::tempdir().expect("fixture directory");
        let binary = dir.path().join("agy-fixture.bin");
        // Whole-second timestamps round-trip on filesystems with coarse
        // timestamp granularity.
        let base_time = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let set_mtime = |path: &Path, time: SystemTime| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .and_then(|file| file.set_modified(time))
                .expect("set fixture mtime");
        };

        std::fs::write(&binary, b"aaa").expect("write binary");
        set_mtime(&binary, base_time);
        let key = agy_version_key(&binary).expect("fixture metadata");
        store_agy_version(key, "1.2.2");
        assert_eq!(cached_agy_version(&binary).as_deref(), Some("1.2.2"));

        // A new modified time alone misses the cache.
        set_mtime(&binary, base_time + Duration::from_secs(60));
        assert_eq!(
            cached_agy_version(&binary),
            None,
            "a changed mtime must miss the cache"
        );

        // A new length alone misses the cache at the original modified time.
        std::fs::write(&binary, b"aaaa").expect("rewrite binary");
        set_mtime(&binary, base_time);
        assert_eq!(
            cached_agy_version(&binary),
            None,
            "a changed length must miss the cache"
        );

        // A missing file has no metadata key, so it never hits and never stores.
        let missing = dir.path().join("missing.bin");
        assert!(agy_version_key(&missing).is_none());
        assert_eq!(cached_agy_version(&missing), None);
    }

    #[test]
    fn stored_version_is_not_found_under_replacement_metadata() {
        let dir = tempfile::tempdir().expect("fixture directory");
        let binary = dir.path().join("agy-fixture.bin");
        std::fs::write(&binary, b"aaa").expect("write binary");
        let pre_probe_key = agy_version_key(&binary).expect("fixture metadata");
        // The binary is replaced after the pre-probe key was taken, so the
        // insert lands under metadata the file no longer has.
        std::fs::write(&binary, b"aaaa").expect("replace binary");
        store_agy_version(pre_probe_key, "1.1.10");

        assert_eq!(
            cached_agy_version(&binary),
            None,
            "a version stored under pre-probe metadata must not be found under the replacement"
        );
    }

    #[tokio::test]
    async fn output_capture_retains_only_the_configured_limit() {
        let output = read_output_limited(b"0123456789".as_slice(), 4)
            .await
            .expect("output reader should succeed");

        assert_eq!(output.bytes, b"0123");
        assert!(output.exceeded_limit);

        let output = read_output_limited(b"0123".as_slice(), 4)
            .await
            .expect("output reader should succeed");
        assert_eq!(output.bytes, b"0123");
        assert!(!output.exceeded_limit);
    }

    fn output(bytes: &[u8], exceeded_limit: bool) -> BoundedOutput {
        BoundedOutput {
            bytes: bytes.to_vec(),
            exceeded_limit,
        }
    }

    #[test]
    fn oversized_output_on_either_stream_fails_before_the_exit_status() {
        let cases = [
            (output(b"{}", true), output(b"", false), Some(0)),
            (output(b"{}", false), output(b"noise", true), Some(0)),
            (output(b"", true), output(b"not logged in", false), Some(1)),
        ];
        for (stdout, stderr, exit_code) in cases {
            let failure = finish_run(stdout, stderr, exit_code, REPORT_TOO_LARGE)
                .expect_err("oversized output must be rejected");
            assert_eq!(failure.reason(), LiveFailureReason::Unclassified);
            assert!(matches!(
                failure.into_error(),
                ProviderError::Parse(message) if message == REPORT_TOO_LARGE
            ));
        }
    }

    #[test]
    fn successful_run_returns_stdout_and_ignores_stderr() {
        let stdout = finish_run(
            output(b"{\"ok\":true}", false),
            output(b"warning: not logged in to telemetry", false),
            Some(0),
            REPORT_TOO_LARGE,
        )
        .expect("exit 0 succeeds");
        assert_eq!(stdout, b"{\"ok\":true}");
    }

    #[test]
    fn failed_run_is_classified_without_echoing_stderr() {
        let failure = finish_run(
            output(b"", false),
            output(b"synthetic-private-diagnostic", false),
            Some(7),
            REPORT_TOO_LARGE,
        )
        .expect_err("exit 7 fails");
        assert_eq!(
            failure.reason(),
            LiveFailureReason::CliReport(CliPrintFailure::Exited {
                code: 7,
                reason: ExitReason::Unspecified,
            })
        );
        let message = failure.into_error().to_string();
        assert_eq!(message, "Antigravity CLI usage report failed: agy exited 7");
        assert!(!message.contains("synthetic-private-diagnostic"));

        let failure = finish_run(
            output(b"", false),
            output(b"", false),
            None,
            REPORT_TOO_LARGE,
        )
        .expect_err("a run without an exit code fails");
        assert_eq!(
            failure.reason(),
            LiveFailureReason::CliReport(CliPrintFailure::Exited {
                code: -1,
                reason: ExitReason::Unspecified,
            })
        );
    }

    #[test]
    fn signed_out_run_requires_authentication() {
        let failure = finish_run(
            output(b"", false),
            output(b"Select login method:", false),
            Some(1),
            REPORT_TOO_LARGE,
        )
        .expect_err("a login prompt fails");
        assert!(failure.is_auth_required());
        assert!(failure.offline_detail().is_none());
    }

    #[tokio::test]
    async fn missing_agy_executable_is_classified() {
        let dir = tempfile::tempdir().expect("fixture directory");
        // Pass reachability=true: this test is about classifying a missing
        // binary, and must not depend on the network.
        let failure =
            fetch_print_usage_if_reachable(&dir.path().join("agy.exe"), VERSION_TIMEOUT, true)
                .await
                .expect_err("a missing executable cannot report usage");
        assert_eq!(
            failure.reason(),
            LiveFailureReason::CliReport(CliPrintFailure::ExecutableNotFound)
        );
        assert_eq!(
            failure.into_error().to_string(),
            "Antigravity CLI usage report failed: agy executable not found"
        );
    }

    /// Version-probe timeout for the `agy.cmd` fixtures. cmd.exe startup on a
    /// loaded CI runner can exceed the production 3 s limit.
    #[cfg(windows)]
    const FIXTURE_VERSION_TIMEOUT: Duration = Duration::from_secs(30);

    /// A stand-in `agy` that reports a supported version and then fails the
    /// usage report with fixed stderr and exit code.
    #[cfg(windows)]
    fn failing_agy(stderr: &str, exit_code: i32) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("fixture directory");
        std::fs::write(dir.path().join("stderr.txt"), stderr).expect("stderr fixture");
        std::fs::write(
            dir.path().join("agy.cmd"),
            format!(
                "@echo off\r\nif \"%~1\"==\"--version\" (\r\n  echo 1.2.2\r\n  exit /b 0\r\n)\r\n>&2 type \"%~dp0stderr.txt\"\r\nexit /b {exit_code}\r\n"
            ),
        )
        .expect("agy fixture");
        dir
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn failed_print_usage_process_is_classified_without_leaking_stderr() {
        let cases = [
            ("synthetic-private-diagnostic", 7, ExitReason::Unspecified),
            (
                r#"Eligibility check failed: failed to get profile picture: Get "https://lh3.googleusercontent.com/a/private": EOF"#,
                1,
                ExitReason::EligibilityNetwork,
            ),
            (
                "Eligibility check failed: account does not support Google ToS",
                1,
                ExitReason::Ineligible,
            ),
            (
                r#"Post "https://usage.invalid/v1": dial tcp: no such host"#,
                1,
                ExitReason::Network,
            ),
        ];
        for (stderr, code, reason) in cases {
            let fixture = failing_agy(stderr, code);
            let failure = fetch_print_usage_with_version_timeout(
                &fixture.path().join("agy.cmd"),
                FIXTURE_VERSION_TIMEOUT,
            )
            .await
            .expect_err("a failing agy cannot report usage");
            assert_eq!(
                failure.reason(),
                LiveFailureReason::CliReport(CliPrintFailure::Exited { code, reason }),
                "{stderr}"
            );
            let detail = failure
                .offline_detail()
                .expect("offline explanation")
                .value()
                .to_string();
            let message = failure.into_error().to_string();
            for secret in [
                "synthetic-private-diagnostic",
                "googleusercontent",
                "usage.invalid",
            ] {
                assert!(!message.contains(secret), "{secret} leaked into {message}");
                assert!(!detail.contains(secret), "{secret} leaked into {detail}");
            }
        }
    }

    #[test]
    fn subprocess_uses_private_workdir_and_scrubs_oauth_credentials() {
        let workdir = PrivateWorkdir::create().expect("private working directory");
        let path = workdir.path().to_path_buf();
        assert!(path.is_dir());
        assert_ne!(path, std::env::temp_dir());

        {
            let command = prepare_command(Path::new("agy"), &["--version"], workdir.path());
            let standard_command = command.as_std();

            assert_eq!(standard_command.get_current_dir(), Some(workdir.path()));
            assert!(standard_command.get_envs().any(|(key, value)| {
                key == std::ffi::OsStr::new(OAUTH_CREDENTIALS_ENV) && value.is_none()
            }));
        }

        drop(workdir);
        assert!(!path.exists());
    }

    #[cfg(windows)]
    fn process_is_alive(pid: u32) -> bool {
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            WaitForSingleObject,
        };

        // SAFETY: OpenProcess returns a handle owned by this function and closed below.
        match unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
        } {
            Ok(handle) => {
                // SAFETY: `handle` is a valid process handle.
                let exited = unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0;
                // SAFETY: closing the handle returned by OpenProcess exactly once.
                drop(unsafe { CloseHandle(handle) });
                !exited
            }
            Err(_) => false,
        }
    }

    #[cfg(windows)]
    struct KillOnDrop(std::process::Child);

    #[cfg(windows)]
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            drop(self.0.kill());
            drop(self.0.wait());
        }
    }

    #[cfg(windows)]
    fn windows_ping_path() -> PathBuf {
        let root = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|root| root.is_absolute())
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32").join("PING.EXE")
    }

    #[cfg(windows)]
    async fn wait_until(mut condition: impl FnMut() -> bool, what: &str) {
        // The bound only matters when the condition never holds. A passing run
        // returns as soon as the condition is true. The old 15 s bound was hit
        // on a loaded CI VM while the probe PowerShell was still starting.
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !condition() {
            assert!(std::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn dropping_the_probe_reaps_descendants_but_not_unrelated_processes() {
        let workdir = PrivateWorkdir::create().expect("private working directory");
        let marker = workdir.path().join("descendant.pid");
        // The descendant and the bystander are native PING.EXE processes instead of
        // extra PowerShells, so they add no cold-start CPU load beside the probe.
        // Only their process identities matter here, not what they run.
        let script = format!(
            "$p = Start-Process -PassThru -WindowStyle Hidden -FilePath '{}' \
             -ArgumentList '-n','120','127.0.0.1'; \
             Set-Content -LiteralPath '{}' -Value $p.Id; Start-Sleep -Seconds 120",
            windows_ping_path().display(),
            marker.display()
        );
        // An unrelated process started outside the probe must survive the reap.
        let bystander = KillOnDrop(
            std::process::Command::new(windows_ping_path())
                .args(["-n", "120", "127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start bystander"),
        );

        let mut command = AsyncCommand::new(crate::updater::windows_powershell_path());
        command
            .args(["-NoLogo", "-NoProfile", "-Command", &script])
            .current_dir(workdir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let (child, containment) = spawn_contained(&mut command).expect("spawn contained probe");
        let probe_pid = child.id().expect("probe pid");

        let mut descendant = None;
        wait_until(
            || {
                descendant = std::fs::read_to_string(&marker)
                    .ok()
                    .and_then(|text| text.trim().parse::<u32>().ok());
                descendant.is_some()
            },
            "descendant pid",
        )
        .await;
        let descendant = descendant.expect("descendant pid");
        assert!(process_is_alive(descendant));

        // kill_on_drop only kills the direct child: the descendant survives it
        // and is reaped only when the job closes.
        drop(child);
        // Wait until the direct child has exited, then keep the settle: the
        // descendant check must still hold a moment after the parent dies, not
        // only at the instant it does.
        wait_until(|| !process_is_alive(probe_pid), "probe exited").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(
            process_is_alive(descendant),
            "kill_on_drop alone must not be what reaps the descendant"
        );
        drop(containment);
        wait_until(|| !process_is_alive(descendant), "descendant reaped").await;
        assert!(process_is_alive(bystander.0.id()));
    }

    #[test]
    fn usage_fallback_uses_exact_noninteractive_command_and_bounded_timeouts() {
        assert_eq!(VERSION_ARGS, ["--version"]);
        assert_eq!(
            USAGE_ARGS,
            [
                "-p",
                "/usage",
                "--output-format",
                "json",
                "--print-timeout",
                "90s"
            ]
        );
        assert_eq!(VERSION_TIMEOUT, Duration::from_secs(3));
        assert_eq!(REPORT_TIMEOUT, Duration::from_secs(90));

        let workdir = PrivateWorkdir::create().expect("private working directory");
        let version_command = prepare_command(Path::new("agy"), &VERSION_ARGS, workdir.path());
        assert_eq!(
            version_command
                .as_std()
                .get_args()
                .map(|arg| arg.to_str())
                .collect::<Vec<_>>(),
            vec![Some("--version")]
        );

        let command = prepare_command(Path::new("agy"), &USAGE_ARGS, workdir.path());
        let standard_command = command.as_std();
        assert_eq!(
            standard_command
                .get_args()
                .map(|arg| arg.to_str())
                .collect::<Vec<_>>(),
            vec![
                Some("-p"),
                Some("/usage"),
                Some("--output-format"),
                Some("json"),
                Some("--print-timeout"),
                Some("90s")
            ]
        );
    }

    #[test]
    fn every_cli_child_carries_the_auto_update_override() {
        let workdir = PrivateWorkdir::create().expect("private working directory");
        for args in [&VERSION_ARGS[..], &USAGE_ARGS[..]] {
            let command = prepare_command(Path::new("agy"), args, workdir.path());
            assert!(command.as_std().get_envs().any(|(key, value)| {
                key == std::ffi::OsStr::new(DISABLE_AUTO_UPDATE_ENV)
                    && value == Some(std::ffi::OsStr::new("true"))
            }));
        }
    }

    /// The fixture records `<first arg>:<AGY_CLI_DISABLE_AUTO_UPDATE>` for each
    /// call, so the test sees the environment the real child process received.
    #[cfg(windows)]
    #[tokio::test]
    async fn version_and_print_children_see_auto_update_disabled() {
        let dir = tempfile::tempdir().expect("fixture directory");
        std::fs::write(
            dir.path().join("agy.cmd"),
            "@echo off\r\n(echo %~1:%AGY_CLI_DISABLE_AUTO_UPDATE%)>> \"%~dp0guards.txt\"\r\nif \"%~1\"==\"--version\" echo 1.2.2\r\nexit /b 0\r\n",
        )
        .expect("agy fixture");
        let binary = dir.path().join("agy.cmd");

        let version = agy_version(&binary, FIXTURE_VERSION_TIMEOUT)
            .await
            .expect("version fixture runs");
        assert_eq!(version, "1.2.2");
        // The print fixture exits 0 with no report; only its environment matters.
        run_cli_command(
            &binary,
            &USAGE_ARGS,
            FIXTURE_VERSION_TIMEOUT,
            REPORT_TOO_LARGE,
        )
        .await
        .ok();

        let guards =
            std::fs::read_to_string(dir.path().join("guards.txt")).expect("guard log written");
        assert_eq!(guards, "--version:true\r\n-p:true\r\n");
    }

    /// Counts `agy` spawns through the `spawns.txt` marker the counting
    /// fixture appends to, like `spawned.txt` in the offline-gate test.
    #[cfg(windows)]
    fn spawn_count(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("spawns.txt"))
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }

    /// An `agy.cmd` fixture that appends one `ran` line per invocation, answers
    /// `--version` with `version_output` and `version_code`, and fails any
    /// other invocation.
    #[cfg(windows)]
    fn counting_agy(dir: &Path, version_output: &str, version_code: i32) -> PathBuf {
        let binary = dir.join("agy.cmd");
        std::fs::write(
            &binary,
            format!(
                "@echo off\r\n(echo ran)>>\"%~dp0spawns.txt\"\r\nif \"%~1\"==\"--version\" (\r\n  echo {version_output}\r\n  exit /b {version_code}\r\n)\r\nexit /b 1\r\n"
            ),
        )
        .expect("agy fixture");
        binary
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn agy_version_spawns_once_per_unchanged_binary() {
        let dir = tempfile::tempdir().expect("fixture directory");
        let binary = counting_agy(dir.path(), "1.2.2", 0);

        let version = agy_version(&binary, FIXTURE_VERSION_TIMEOUT)
            .await
            .expect("version fixture runs");
        assert_eq!(version, "1.2.2");
        // The second lookup in the same refresh, and every later refresh,
        // reuses the cached version instead of spawning `agy --version` again.
        let version = agy_version(&binary, FIXTURE_VERSION_TIMEOUT)
            .await
            .expect("cached version");
        assert_eq!(version, "1.2.2");
        assert!(managed_spawn_is_csrf_gated(Some(binary.clone())).await);
        assert_eq!(spawn_count(dir.path()), 1);

        // A replaced binary (new length and modified time) misses the cache.
        std::fs::write(
            &binary,
            "@echo off\r\nrem agy upgraded: this fixture is longer\r\n(echo ran)>>\"%~dp0spawns.txt\"\r\nif \"%~1\"==\"--version\" (\r\n  echo 1.3.0\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
        )
        .expect("replace agy fixture");
        let version = agy_version(&binary, FIXTURE_VERSION_TIMEOUT)
            .await
            .expect("replaced binary is probed again");
        assert_eq!(version, "1.3.0");
        assert_eq!(spawn_count(dir.path()), 2);
    }

    /// The fixture appends a line to itself during `--version`, standing in
    /// for an `agy` upgrade that lands while the probe runs.
    #[cfg(windows)]
    #[tokio::test]
    async fn agy_version_changed_during_probe_is_not_cached() {
        let dir = tempfile::tempdir().expect("fixture directory");
        let binary = dir.path().join("agy.cmd");
        std::fs::write(
            &binary,
            "@echo off\r\n(echo ran)>>\"%~dp0spawns.txt\"\r\nif \"%~1\"==\"--version\" (\r\n  echo 1.2.2\r\n  (echo upgraded)>>\"%~f0\"\r\n  exit /b 0\r\n)\r\nexit /b 1\r\n",
        )
        .expect("agy fixture");

        let version = agy_version(&binary, FIXTURE_VERSION_TIMEOUT)
            .await
            .expect("version fixture runs");
        assert_eq!(version, "1.2.2");
        assert_eq!(
            cached_agy_version(&binary),
            None,
            "a binary replaced mid-probe must not cache the probed version"
        );

        // With nothing cached, the next lookup probes the new binary again.
        let version = agy_version(&binary, FIXTURE_VERSION_TIMEOUT)
            .await
            .expect("second probe");
        assert_eq!(version, "1.2.2");
        assert_eq!(spawn_count(dir.path()), 2);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_failed_agy_version_lookup_is_retried() {
        let dir = tempfile::tempdir().expect("fixture directory");
        let binary = counting_agy(dir.path(), "", 1);

        for _ in 0..2 {
            agy_version(&binary, FIXTURE_VERSION_TIMEOUT)
                .await
                .expect_err("a failing agy cannot report a version");
        }
        assert_eq!(
            spawn_count(dir.path()),
            2,
            "failures are not cached; the next lookup retries the spawn"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn an_unparseable_agy_version_is_not_cached() {
        let dir = tempfile::tempdir().expect("fixture directory");
        let binary = counting_agy(dir.path(), "not-a-version", 0);

        for _ in 0..2 {
            let version = agy_version(&binary, FIXTURE_VERSION_TIMEOUT)
                .await
                .expect("the spawn itself succeeds");
            assert_eq!(version, "not-a-version");
        }
        assert_eq!(
            spawn_count(dir.path()),
            2,
            "only parseable versions are cached"
        );
    }

    #[test]
    fn every_cli_child_carries_the_browser_override() {
        let workdir = PrivateWorkdir::create().expect("private working directory");
        for args in [&VERSION_ARGS[..], &USAGE_ARGS[..]] {
            let command = prepare_command(Path::new("agy"), args, workdir.path());
            assert!(command.as_std().get_envs().any(|(key, value)| {
                key == std::ffi::OsStr::new(BROWSER_ENV)
                    && value == Some(std::ffi::OsStr::new("false"))
            }));
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn offline_gate_spawns_no_agy_and_a_reachable_gate_does() {
        let dir = tempfile::tempdir().expect("fixture directory");
        let marker = dir.path().join("spawned.txt");
        let binary = dir.path().join("agy.cmd");
        std::fs::write(
            &binary,
            "@echo off\r\necho ran>> \"%~dp0spawned.txt\"\r\nexit /b 0\r\n",
        )
        .expect("agy fixture");
        let spawns = || {
            std::fs::read_to_string(&marker)
                .map(|text| text.lines().count())
                .unwrap_or(0)
        };

        let failure = fetch_print_usage_if_reachable(&binary, FIXTURE_VERSION_TIMEOUT, false)
            .await
            .expect_err("offline gate should skip spawning agy");
        assert_eq!(failure.reason(), LiveFailureReason::CannotConnect);
        assert!(!failure.is_auth_required());
        // Offline means zero agy spawns. Browser OAuth only starts inside agy.
        assert_eq!(spawns(), 0, "agy must not be spawned while offline");

        // Positive control: the same fixture is spawned once the gate allows it.
        fetch_print_usage_if_reachable(&binary, FIXTURE_VERSION_TIMEOUT, true)
            .await
            .ok();
        assert!(spawns() >= 1, "the reachable gate must reach agy");
    }

    #[tokio::test]
    async fn a_stalled_address_does_not_hide_a_working_one() {
        // The first address never answers, as a dropped route would; the second
        // connects at once. Listed in that order, as a resolver might return them.
        let stalled: std::net::SocketAddr = "192.0.2.1:443".parse().expect("address");
        let working: std::net::SocketAddr = "192.0.2.2:443".parse().expect("address");
        let budget = Duration::from_secs(3);
        let started = tokio::time::Instant::now();
        let reachable =
            any_address_connects([stalled, working], started + budget, |address| async move {
                if address == stalled {
                    std::future::pending::<bool>().await
                } else {
                    true
                }
            })
            .await;
        assert!(reachable, "the working address must be found");
        assert!(
            started.elapsed() < budget,
            "the working address must not wait for the stalled one"
        );
    }

    #[tokio::test]
    async fn a_stalled_only_address_is_bounded_by_the_deadline() {
        let stalled: std::net::SocketAddr = "192.0.2.1:443".parse().expect("address");
        let deadline = tokio::time::Instant::now() + Duration::from_millis(200);
        let reachable = any_address_connects([stalled], deadline, |_| async {
            std::future::pending::<bool>().await
        })
        .await;
        assert!(!reachable);
        assert!(tokio::time::Instant::now() < deadline + Duration::from_secs(1));
    }

    #[tokio::test]
    async fn real_connects_find_a_local_listener_and_reject_a_closed_port() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a local listener");
        let open = listener.local_addr().expect("listener address");
        // Take a free local port, then close it so connects are refused.
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|probe| probe.local_addr())
            .expect("free local port");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let connect =
            |address| async move { tokio::net::TcpStream::connect(address).await.is_ok() };
        assert!(any_address_connects([closed, open], deadline, connect).await);
        assert!(!any_address_connects([closed], deadline, connect).await);
        assert!(!any_address_connects(Vec::new(), deadline, connect).await);
    }

    #[test]
    fn proxy_env_detection_accepts_either_case_and_ignores_empty_values() {
        for name in PROXY_ENV_VARS {
            let lookup =
                |key: &str| (key == name).then(|| OsString::from("http://proxy.invalid:8080"));
            assert!(
                proxy_env_configured(lookup),
                "{name} should count as a proxy"
            );
        }
        assert!(!proxy_env_configured(|_: &str| Some(OsString::new())));
        assert!(!proxy_env_configured(|_: &str| None));
    }

    #[tokio::test]
    async fn a_refused_passive_probe_reports_the_shared_offline_failure() {
        // The managed path returns oauth_unreachable() instead of running the
        // passive probe, so both must report the same failure.
        let error = fetch_print_usage_if_reachable(
            Path::new("agy-that-must-not-run.exe"),
            Duration::from_secs(1),
            false,
        )
        .await
        .expect_err("a refused probe must not run agy");
        assert_eq!(error.to_string(), oauth_unreachable().to_string());
    }

    #[tokio::test]
    async fn configured_proxy_skips_the_reachability_gate() {
        let probed = std::cell::Cell::new(false);
        let probe_flag = &probed;
        let allowed = passive_probe_allowed_with(
            |key: &str| (key == "ALL_PROXY").then(|| OsString::from("http://proxy.invalid:8080")),
            move || async move {
                probe_flag.set(true);
                false
            },
        )
        .await;
        assert!(allowed, "a configured proxy must skip the gate");
        assert!(
            !probed.get(),
            "the direct TCP probe must not run behind a proxy"
        );
    }

    #[tokio::test]
    async fn without_a_proxy_the_reachability_result_decides() {
        assert!(!passive_probe_allowed_with(|_: &str| None, || async { false }).await);
        assert!(passive_probe_allowed_with(|_: &str| None, || async { true }).await);
    }
}
