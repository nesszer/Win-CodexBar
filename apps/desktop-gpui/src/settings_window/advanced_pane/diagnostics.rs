//! Diagnostics copy (apps/desktop-tauri/src-tauri/src/commands/diagnostics.rs).
//! Ported: the same report with the redacted log tail and the log path reduced to
//! its last three segments. The version line reads "unknown": the GPUI crate's own
//! version is 0.0.0 and rust/src exposes no public version constant.

use std::path::Path;

use codexbar::settings::UpdateChannel;

/// The last three segments of \`path\`, or "unresolvable" when there are fewer.
pub(crate) fn config_relative_path(path: Option<&Path>) -> String {
    let Some(path) = path else {
        return "unresolvable".to_string(); // TODO locale
    };
    let segments: Vec<String> = path
        .iter()
        .map(|segment| segment.to_string_lossy().into_owned())
        .collect();
    if segments.len() < 3 {
        return "unresolvable".to_string(); // TODO locale
    }
    segments[segments.len() - 3..].join("/")
}

pub(crate) fn channel_label(channel: &UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "stable",
        UpdateChannel::Beta => "beta",
    }
}

/// The report text, in the same line order as the Tauri command.
pub(crate) fn diagnostics_report(
    channel: &str,
    log_path: Option<&Path>,
    log_tail: Option<&str>,
) -> String {
    let log_dir = config_relative_path(log_path);
    let tail = log_tail.unwrap_or("log file unavailable"); // TODO locale
    format!(
        "CodexBar diagnostics\n-------------------\nversion: unknown\nos: {}\nchannel: {channel}\nlog file: {log_dir}\n--- last log lines (redacted) ---\n{tail}",
        std::env::consts::OS
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_path_keeps_last_three_segments() {
        assert_eq!(
            config_relative_path(Some(Path::new("/a/b/c/d/log.txt"))),
            "c/d/log.txt"
        );
    }

    #[test]
    fn relative_path_is_unresolvable_when_short_or_missing() {
        assert_eq!(config_relative_path(None), "unresolvable");
        assert_eq!(
            config_relative_path(Some(Path::new("log.txt"))),
            "unresolvable"
        );
    }

    #[test]
    fn channel_labels_are_lowercase() {
        assert_eq!(channel_label(&UpdateChannel::Stable), "stable");
        assert_eq!(channel_label(&UpdateChannel::Beta), "beta");
    }

    #[test]
    fn report_has_header_and_fallback_tail() {
        let report = diagnostics_report("beta", Some(Path::new("/a/b/c/d/log.txt")), None);
        assert!(report.starts_with("CodexBar diagnostics\n"));
        assert!(report.contains("channel: beta\n"));
        assert!(report.contains("log file: c/d/log.txt\n"));
        assert!(report.ends_with("log file unavailable"));
    }
}
