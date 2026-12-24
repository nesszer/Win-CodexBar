//! `grok usage --json` fallback for Grok Build releases that dropped the ACP
//! `_x.ai/billing` method (upstream #5427). The CLI answers from its own
//! sign-in. CodexBar reads only its stdout, and never reads or writes
//! `~/.grok/auth.json` on this path.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

use super::billing::GrokBillingSnapshot;
use super::credits_proxy::{BearerBilling, parse_timestamp};
use super::grok_plan_display_name;
use crate::core::ProviderError;

const USAGE_ARGS: [&str; 2] = ["usage", "--json"];
/// Upstream budget for `grok usage --json`.
const USAGE_TIMEOUT: Duration = Duration::from_secs(15);
/// Upper bound on one reply. A usage answer is a few hundred bytes.
const MAX_OUTPUT_BYTES: usize = 128 * 1024;
/// How long a killed child gets to be reaped before the caller moves on.
const EXIT_GRACE: Duration = Duration::from_secs(1);
/// A weekly period is explicit, so its window length is known without a reset.
const WEEKLY_WINDOW_MINUTES: u32 = 7 * 24 * 60;
/// Shown when the CLI answers `modelEndpoint`: it reports no quota for this sign-in.
pub(super) const MODEL_ENDPOINT_HINT: &str = "Grok CLI returned modelEndpoint without quota. Use a SuperGrok OAuth token or Browser cookies.";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs `grok usage --json` and returns the weekly-style usage it reports.
///
/// `Err` only for the `modelEndpoint` answer, carrying [`MODEL_ENDPOINT_HINT`].
/// `Ok(None)` when the command cannot start, fails, times out or does not carry
/// a usable answer. The caller then keeps its original billing error.
pub(super) async fn fetch(program: &Path) -> Result<Option<BearerBilling>, ProviderError> {
    let Some(stdout) = run(program).await else {
        return Ok(None);
    };
    parse_usage(&stdout)
}

async fn run(program: &Path) -> Option<Vec<u8>> {
    let mut command = Command::new(program);
    command
        .args(USAGE_ARGS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);

    let mut child = command.spawn().ok()?;
    let outcome = tokio::time::timeout(USAGE_TIMEOUT, read_output(&mut child)).await;
    // The CLI is stopped on every path: success, failure or timeout.
    child.start_kill().ok();
    tokio::time::timeout(EXIT_GRACE, child.wait()).await.ok();
    outcome.ok().flatten()
}

/// The stdout of a successful run, or `None` for an oversized or failed one.
async fn read_output(child: &mut Child) -> Option<Vec<u8>> {
    let stdout = child.stdout.as_mut()?;
    let mut buffer = Vec::new();
    // One byte past the cap tells an oversized reply apart from one that fits.
    let mut limited = stdout.take(MAX_OUTPUT_BYTES as u64 + 1);
    limited.read_to_end(&mut buffer).await.ok()?;
    if buffer.len() > MAX_OUTPUT_BYTES {
        return None;
    }
    let status = child.wait().await.ok()?;
    status.success().then_some(buffer)
}

/// Reads the CLI's answer. A `modelEndpoint` status is the one unusable answer
/// that carries a message. Every other unusable reply yields `Ok(None)`.
fn parse_usage(stdout: &[u8]) -> Result<Option<BearerBilling>, ProviderError> {
    let Ok(json) = serde_json::from_slice::<Value>(stdout) else {
        return Ok(None);
    };
    if json.get("status").and_then(Value::as_str) == Some("modelEndpoint") {
        return Err(ProviderError::Other(MODEL_ENDPOINT_HINT.to_string()));
    }
    Ok(usable_answer(&json))
}

/// Accepts only `status` "ok", a `null` `partialFailure` and a finite
/// `usedPercent` from 0 to 100 that is a number, not a boolean.
fn usable_answer(json: &Value) -> Option<BearerBilling> {
    if json.get("status").and_then(Value::as_str) != Some("ok") {
        return None;
    }
    if json.get("partialFailure") != Some(&Value::Null) {
        return None;
    }
    let used_percent = json.get("usedPercent")?.as_f64()?;
    if !used_percent.is_finite() || !(0.0..=100.0).contains(&used_percent) {
        return None;
    }
    let weekly = json
        .get("period")
        .and_then(Value::as_str)
        .is_some_and(|period| period.eq_ignore_ascii_case("weekly"));
    Some(BearerBilling {
        billing: GrokBillingSnapshot {
            used_percent: Some(used_percent),
            used_percent_is_wire_published: true,
            used_percent_is_implicit_zero: false,
            resets_at: parse_timestamp(json.get("resetsAt").and_then(Value::as_str)),
            window_minutes: weekly.then_some(WEEKLY_WINDOW_MINUTES),
            product_usage: Vec::new(),
        },
        subscription_tier: grok_plan_display_name(json.get("plan").and_then(Value::as_str)),
        prepaid_balance_usd: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::grok::GrokCredentials;

    #[test]
    fn weekly_answer_maps_percent_window_reset_and_plan() {
        let bytes = br#"{"status":"ok","period":"weekly","usedPercent":42.5,"resetsAt":"2026-12-21T00:00:00Z","partialFailure":null,"plan":"supergrok_heavy"}"#;
        let bearer = parse_usage(bytes)
            .expect("a weekly answer is usable")
            .expect("usable");
        assert_eq!(bearer.billing.used_percent, Some(42.5));
        assert!(bearer.billing.used_percent_is_wire_published);
        assert_eq!(bearer.billing.window_minutes, Some(10_080));
        assert_eq!(
            bearer.billing.resets_at.map(|reset| reset.to_rfc3339()),
            Some("2026-12-21T00:00:00+00:00".to_string())
        );
        assert_eq!(bearer.subscription_tier.as_deref(), Some("SuperGrok Heavy"));
        assert_eq!(bearer.prepaid_balance_usd, None);
    }

    #[test]
    fn other_periods_keep_the_reset_but_invent_no_window() {
        let bytes = br#"{"status":"ok","period":"monthly","usedPercent":10,"resetsAt":"2026-12-21T00:00:00Z","partialFailure":null}"#;
        let bearer = parse_usage(bytes)
            .expect("a monthly answer is usable")
            .expect("usable");
        assert_eq!(bearer.billing.window_minutes, None);
        assert!(bearer.billing.resets_at.is_some());
    }

    #[test]
    fn unusable_answers_are_rejected() {
        let rejected = [
            "not json",
            r#"{"status":"error","period":"weekly","usedPercent":10,"partialFailure":null}"#,
            r#"{"status":"ok","period":"weekly","usedPercent":10}"#,
            r#"{"status":"ok","period":"weekly","usedPercent":10,"partialFailure":"quota"}"#,
            r#"{"status":"ok","period":"weekly","usedPercent":true,"partialFailure":null}"#,
            r#"{"status":"ok","period":"weekly","usedPercent":"10","partialFailure":null}"#,
            r#"{"status":"ok","period":"weekly","usedPercent":101,"partialFailure":null}"#,
            r#"{"status":"ok","period":"weekly","usedPercent":-1,"partialFailure":null}"#,
            r#"{"status":"ok","period":"weekly","partialFailure":null}"#,
        ];
        for raw in rejected {
            assert!(
                matches!(parse_usage(raw.as_bytes()), Ok(None)),
                "accepted: {raw}"
            );
        }
    }

    #[test]
    fn team_principal_is_detected_case_and_space_insensitively() {
        let mut credentials = GrokCredentials::from_bearer("token");
        assert!(!credentials.is_team_principal());
        credentials.principal_type = Some(" Team ".to_string());
        assert!(credentials.is_team_principal());
        credentials.principal_type = Some("User".to_string());
        assert!(!credentials.is_team_principal());
    }

    #[test]
    fn model_endpoint_answer_carries_the_hint() {
        let bytes = br#"{"status":"modelEndpoint"}"#;
        let error = parse_usage(bytes).expect_err("a modelEndpoint answer is a hint");
        assert!(
            matches!(&error, ProviderError::Other(message) if message == MODEL_ENDPOINT_HINT),
            "{error}"
        );
    }

    #[cfg(unix)]
    fn script(dir: &std::path::Path, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("grok-usage-fixture");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write fixture");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fixture");
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_the_usage_command_and_reads_its_stdout() {
        let dir = tempfile::tempdir().expect("temp dir");
        let program = script(
            dir.path(),
            r#"printf '%s\n' '{"status":"ok","period":"weekly","usedPercent":7,"partialFailure":null}'"#,
        );
        let bearer = fetch(&program)
            .await
            .expect("usage answer")
            .expect("usable");
        assert_eq!(bearer.billing.used_percent, Some(7.0));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_usage_command_yields_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let program = script(
            dir.path(),
            r#"printf '%s\n' '{"status":"ok","period":"weekly","usedPercent":7,"partialFailure":null}'; exit 3"#,
        );
        assert!(matches!(fetch(&program).await, Ok(None)));
    }
}
