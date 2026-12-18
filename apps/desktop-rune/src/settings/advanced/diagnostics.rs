//! Diagnostics copy (Tauri commands/diagnostics.rs; GPUI advanced_pane/diagnostics.rs). The same
//! report: version, OS, channel, the log path reduced to its last three segments and the
//! redacted log tail. The version line is desktop-rune's own CARGO_PKG_VERSION.
//!
//! The two fallback phrases are English only: the locale table has no keys for them.

use std::path::Path;

use codexbar::settings::UpdateChannel;

use crate::settings::SettingsWin;

const UNRESOLVABLE: &str = "unresolvable";
const LOG_UNAVAILABLE: &str = "log file unavailable";

/// The report the Copy button puts on the clipboard, built from the current update channel.
pub(super) fn report(s: &SettingsWin) -> String {
    let log_path = codexbar::logging::log_file_path();
    let log_tail = codexbar::logging::read_log_tail();
    diagnostics_report(
        channel_label(&s.settings.update_channel),
        log_path.as_deref(),
        log_tail.as_deref(),
    )
}

/// The last three segments of the path, or "unresolvable" when there are fewer.
fn config_relative_path(path: Option<&Path>) -> String {
    let Some(path) = path else {
        return UNRESOLVABLE.to_owned();
    };
    let segments: Vec<String> = path
        .iter()
        .map(|segment| segment.to_string_lossy().into_owned())
        .collect();
    if segments.len() < 3 {
        return UNRESOLVABLE.to_owned();
    }
    segments[segments.len() - 3..].join("/")
}

fn channel_label(channel: &UpdateChannel) -> &'static str {
    match channel {
        UpdateChannel::Stable => "stable",
        UpdateChannel::Beta => "beta",
    }
}

/// The report text, in the same line order as the Tauri command.
fn diagnostics_report(channel: &str, log_path: Option<&Path>, log_tail: Option<&str>) -> String {
    let log_dir = config_relative_path(log_path);
    let tail = log_tail.unwrap_or(LOG_UNAVAILABLE);
    format!(
        "CodexBar diagnostics\n-------------------\nversion: {}\nos: {}\nchannel: {channel}\nlog file: {log_dir}\n--- last log lines (redacted) ---\n{tail}",
        env!("CARGO_PKG_VERSION"),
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
