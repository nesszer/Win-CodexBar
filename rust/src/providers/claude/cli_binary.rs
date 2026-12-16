#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Detect the version of the claude CLI
pub(super) fn detect_claude_version() -> Option<String> {
    let claude_path = crate::claude_cli::locate_claude_binary()?;

    #[cfg(windows)]
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let mut cmd = std::process::Command::new(claude_path);
    cmd.args(["--version"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd.output().ok()?;

    if output.status.success() {
        let version_str = String::from_utf8_lossy(&output.stdout);
        super::super::extract_semver(&version_str)
    } else {
        None
    }
}
