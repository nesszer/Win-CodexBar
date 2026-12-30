//! Confirm a Claude CLI sign-out with `claude auth status --json`.
//!
//! The command runs under the same credential-operation lock as the usage
//! probe, in a worker thread so a timed-out check keeps running to completion
//! instead of overlapping the next probe.

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Duration;

/// Serializes auth-status checks in this process; a timed-out check still
/// holds it until its child finishes.
static GATE: Mutex<()> = Mutex::new(());

/// Hard limit for one `auth status --json` run.
const AUTH_STATUS_HARD_LIMIT: Duration = Duration::from_secs(60);
/// Poll interval while waiting for the child to exit.
const AUTH_STATUS_POLL_INTERVAL: Duration = Duration::from_millis(25);
/// How long to wait for the stdout reader once the child has exited.
const AUTH_STATUS_STDOUT_WAIT: Duration = Duration::from_secs(1);

#[cfg(windows)]
type ProbeJob = crate::managed_process::ProcessJob;
#[cfg(not(windows))]
type ProbeJob = ();

#[cfg(windows)]
fn contain_child(child: &std::process::Child) -> Option<ProbeJob> {
    use std::os::windows::io::AsRawHandle;
    let handle = child.as_raw_handle();
    crate::managed_process::ProcessJob::create("claude-auth-status")
        .and_then(|job| job.contain(handle).map(|()| job))
        .inspect_err(|error| {
            tracing::warn!(%error, "Claude auth status probe could not be job-contained");
        })
        .ok()
}

#[cfg(not(windows))]
fn contain_child(_child: &std::process::Child) -> Option<ProbeJob> {
    None
}

/// `Some(true)`/`Some(false)` when `claude auth status --json` answered within
/// `wait`; `None` when the check timed out or could not be run.
pub(super) async fn signed_in(
    program: &Path,
    env: HashMap<String, String>,
    dir: &Path,
    wait: Duration,
) -> Option<bool> {
    signed_in_within(program, env, dir, wait, AUTH_STATUS_HARD_LIMIT).await
}

async fn signed_in_within(
    program: &Path,
    env: HashMap<String, String>,
    dir: &Path,
    wait: Duration,
    hard_limit: Duration,
) -> Option<bool> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let program = program.to_path_buf();
    let dir = dir.to_path_buf();
    let spawned = std::thread::Builder::new()
        .name("claude-auth-status".to_string())
        .spawn(move || {
            let _gate = GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let _operation = super::accounts::CREDENTIAL_OPERATION.blocking_lock();
            if tx.is_closed() {
                return;
            }
            let mut command = Command::new(&program);
            command
                .args(["auth", "status", "--json"])
                .env_clear()
                .envs(&env)
                .current_dir(&dir)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                command.creation_flags(0x0800_0000);
            }
            let Ok(mut child) = command.spawn() else {
                return;
            };
            let job = contain_child(&child);
            let Some(mut stdout) = child.stdout.take() else {
                let _killed = child.kill();
                let _reaped = child.wait();
                return;
            };
            let (bytes_tx, bytes_rx) = std::sync::mpsc::channel();
            let _reader = std::thread::Builder::new()
                .name("claude-auth-status-stdout".to_string())
                .spawn(move || {
                    let mut bytes = Vec::new();
                    let _read = stdout.read_to_end(&mut bytes);
                    let _sent = bytes_tx.send(bytes);
                });
            let deadline = std::time::Instant::now() + hard_limit;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {}
                    Err(_) => break,
                }
                if std::time::Instant::now() >= deadline {
                    let _killed = child.kill();
                    let _reaped = child.wait();
                    break;
                }
                std::thread::sleep(AUTH_STATUS_POLL_INTERVAL);
            }
            #[cfg(windows)]
            drop(job);
            #[cfg(not(windows))]
            let _ = job;
            let bytes = bytes_rx
                .recv_timeout(AUTH_STATUS_STDOUT_WAIT)
                .unwrap_or_default();
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return;
            };
            let Some(logged_in) = value.get("loggedIn").and_then(serde_json::Value::as_bool) else {
                return;
            };
            let _sent = tx.send(logged_in);
        });
    if spawned.is_err() {
        return None;
    }
    tokio::time::timeout(wait, rx)
        .await
        .ok()
        .and_then(Result::ok)
}

/// Tests that run a status check share `GATE` and `CREDENTIAL_OPERATION`, so they run one at a time.
#[cfg(all(test, unix))]
pub(super) static TEST_SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(path, permissions).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timed_out_auth_finishes_without_overlapping_the_next_probe() {
        let _serial = TEST_SERIAL.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("claude");
        std::fs::write(
            &script,
            "#!/bin/sh\n\
             echo start >> events\n\
             if [ ! -e saved ]; then\n\
               sleep 4\n\
               echo finish >> events\n\
               touch saved\n\
             fi\n\
             echo '{\"loggedIn\":true}'\n",
        )
        .unwrap();
        make_executable(&script);

        let first = signed_in(&script, HashMap::new(), dir.path(), Duration::from_secs(2)).await;
        assert_eq!(first, None);

        let second = signed_in(&script, HashMap::new(), dir.path(), Duration::from_secs(30)).await;
        assert_eq!(second, Some(true));

        let events = std::fs::read_to_string(dir.path().join("events")).unwrap();
        assert!(
            events.starts_with("start\nfinish\nstart\n"),
            "events: {events:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nonzero_logged_out_status_is_definitive() {
        let _serial = TEST_SERIAL.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("claude");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' '{\"loggedIn\":false}'\nexit 1\n",
        )
        .unwrap();
        make_executable(&script);

        let status = signed_in(&script, HashMap::new(), dir.path(), Duration::from_secs(5)).await;
        assert_eq!(status, Some(false));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hung_status_child_is_killed_at_the_hard_limit() {
        let _serial = TEST_SERIAL.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("claude");
        std::fs::write(&script, "#!/bin/sh\nsleep 5\necho '{\"loggedIn\":true}'\n").unwrap();
        make_executable(&script);

        let status = signed_in_within(
            &script,
            HashMap::new(),
            dir.path(),
            Duration::from_secs(30),
            Duration::from_millis(200),
        )
        .await;
        assert_eq!(status, None);
    }
}
