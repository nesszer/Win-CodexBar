//! Antigravity hub daemon discovery (#1134).
//!
//! Antigravity 2.x starts its language server in standalone hub mode
//! (`--standalone --subclient_type hub`) without a `--csrf_token` flag. The
//! server still enforces CSRF; the hub publishes the token, its PID and its
//! ports in `<gemini home>/antigravity/daemon/hub_<httpPort>.json`. Files from
//! earlier runs stay in the folder, so a file counts only when its `pid`
//! matches the running language server.

use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Discovery files are a few hundred bytes; skip anything larger.
const MAX_DAEMON_FILE_BYTES: u64 = 16 * 1024;

/// Connection details the hub publishes for one language-server run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct HubDaemon {
    pub(super) csrf_token: String,
    pub(super) https_port: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubDaemonFile {
    pid: u32,
    https_port: u16,
    csrf_token: String,
}

/// Find the hub daemon file for `pid` in the primary Gemini home
/// (`GEMINI_CLI_HOME`, else `~/.gemini`).
pub(super) fn find_for_pid(pid: u32) -> Option<HubDaemon> {
    let home = dirs::home_dir()?;
    let gemini_cli_home = std::env::var("GEMINI_CLI_HOME").ok();
    let gemini_home =
        super::local_history::gemini_home_directories(&home, gemini_cli_home.as_deref(), &[])
            .into_iter()
            .next()?;
    find_in_dir(&daemon_dir(&gemini_home), pid)
}

fn daemon_dir(gemini_home: &Path) -> PathBuf {
    gemini_home.join("antigravity").join("daemon")
}

fn find_in_dir(dir: &Path, pid: u32) -> Option<HubDaemon> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| is_hub_file_name(&entry.file_name().to_string_lossy()))
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_DAEMON_FILE_BYTES)
        })
        .filter_map(|entry| std::fs::read(entry.path()).ok())
        .find_map(|bytes| parse_for_pid(&bytes, pid))
}

fn is_hub_file_name(name: &str) -> bool {
    name.starts_with("hub_") && name.ends_with(".json")
}

fn parse_for_pid(bytes: &[u8], pid: u32) -> Option<HubDaemon> {
    let file: HubDaemonFile = serde_json::from_slice(bytes).ok()?;
    (file.pid == pid && file.https_port > 0 && !file.csrf_token.is_empty()).then_some(HubDaemon {
        csrf_token: file.csrf_token,
        https_port: file.https_port,
    })
}

#[cfg(test)]
mod tests {
    use super::{HubDaemon, daemon_dir, find_in_dir};

    fn write(dir: &std::path::Path, name: &str, body: &str) {
        std::fs::write(dir.join(name), body).expect("write fixture");
    }

    #[test]
    fn matches_the_file_whose_pid_is_running() {
        let home = tempfile::tempdir().expect("tempdir");
        let dir = daemon_dir(home.path());
        std::fs::create_dir_all(&dir).expect("create daemon dir");
        // A stale file from an earlier run and the live one.
        write(
            &dir,
            "hub_53405.json",
            r#"{"pid":111,"httpsPort":53404,"httpPort":53405,"lsVersion":"2.37.0","csrfToken":"stale"}"#,
        );
        write(
            &dir,
            "hub_56610.json",
            r#"{"pid":45140,"httpsPort":56609,"httpPort":56610,"lsVersion":"2.38.0","csrfToken":"live-token"}"#,
        );

        assert_eq!(
            find_in_dir(&dir, 45140),
            Some(HubDaemon {
                csrf_token: "live-token".to_string(),
                https_port: 56609,
            })
        );
        assert_eq!(find_in_dir(&dir, 222), None);
    }

    #[test]
    fn ignores_unusable_files() {
        let home = tempfile::tempdir().expect("tempdir");
        let dir = daemon_dir(home.path());
        std::fs::create_dir_all(&dir).expect("create daemon dir");
        write(&dir, "hub_1.json", "not json");
        write(
            &dir,
            "hub_2.json",
            r#"{"pid":7,"httpsPort":0,"httpPort":2,"csrfToken":"t"}"#,
        );
        write(
            &dir,
            "hub_3.json",
            r#"{"pid":7,"httpsPort":3,"httpPort":4,"csrfToken":""}"#,
        );
        write(
            &dir,
            "other.json",
            r#"{"pid":7,"httpsPort":5,"httpPort":6,"csrfToken":"t"}"#,
        );

        assert_eq!(find_in_dir(&dir, 7), None);
        assert_eq!(find_in_dir(&home.path().join("missing"), 7), None);
    }
}
