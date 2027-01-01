//! Canonical Claude CLI executable discovery.

/// Locate the Claude CLI for shell integrations that need to reopen a session.
pub fn locate_claude_binary() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("CLAUDE_BINARY")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Some(path);
    }

    #[cfg(windows)]
    {
        windows_claude_candidates(
            dirs::data_local_dir(),
            dirs::home_dir(),
            find_windows_claude_in_path(),
        )
        .into_iter()
        .find(|p| p.exists())
    }

    #[cfg(not(windows))]
    {
        crate::host::helper_lookup::find_helper("claude")
    }
}

#[cfg(any(windows, test))]
fn windows_claude_candidates(
    data_local_dir: Option<std::path::PathBuf>,
    home_dir: Option<std::path::PathBuf>,
    path_candidate: Option<std::path::PathBuf>,
) -> Vec<std::path::PathBuf> {
    [
        // Direct install
        data_local_dir
            .as_ref()
            .map(|p| p.join("Programs").join("claude").join("claude.exe")),
        // npm global (AppData\Roaming\npm)
        data_local_dir
            .as_ref()
            .map(|p| p.join("npm").join("claude.cmd")),
        home_dir.as_ref().map(|h| {
            h.join("AppData")
                .join("Roaming")
                .join("npm")
                .join("claude.cmd")
        }),
        // npm global alternate (~\.npm-global)
        home_dir
            .as_ref()
            .map(|h| h.join(".npm-global").join("claude.cmd")),
        // Volta managed
        data_local_dir.as_ref().map(|p| {
            p.join("Volta")
                .join("tools")
                .join("image")
                .join("packages")
                .join("@anthropic-ai")
                .join("claude-code")
                .join("bin")
                .join("claude.cmd")
        }),
        // fnm managed (via shim)
        data_local_dir
            .as_ref()
            .map(|p| p.join("fnm_multishells").join("claude.cmd")),
        // PATH lookup
        path_candidate,
        // Native installer (~\.local\bin)
        home_dir
            .as_ref()
            .map(|h| h.join(".local").join("bin").join("claude.exe")),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[cfg(windows)]
fn find_windows_claude_in_path() -> Option<std::path::PathBuf> {
    // Absolute PATH matches only; `where` would search the working directory first.
    let mut matches = crate::host::helper_lookup::find_all_helpers("claude");

    matches.sort_by_key(|path| {
        match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref()
        {
            Some("cmd") => 0,
            Some("bat") => 1,
            Some("exe") => 2,
            _ => 3,
        }
    });

    matches.into_iter().find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_candidates_try_native_installer_after_existing_sources() {
        let data = std::path::PathBuf::from(r"C:\Users\tester\AppData\Local");
        let home = std::path::PathBuf::from(r"C:\Users\tester");
        let path = std::path::PathBuf::from(r"C:\tools\claude.cmd");
        let candidates =
            windows_claude_candidates(Some(data.clone()), Some(home.clone()), Some(path.clone()));

        assert_eq!(
            candidates.last(),
            Some(&home.join(".local").join("bin").join("claude.exe"))
        );
        assert!(candidates.contains(&data.join("Programs").join("claude").join("claude.exe")));
        assert_eq!(
            candidates.iter().position(|p| p == &path),
            Some(candidates.len() - 2)
        );
    }

    #[test]
    fn native_installer_is_used_when_no_earlier_candidate_exists() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let native = home.join(".local").join("bin").join("claude.exe");
        std::fs::create_dir_all(native.parent().unwrap()).unwrap();
        std::fs::write(&native, b"fixture").unwrap();

        let candidates =
            windows_claude_candidates(Some(root.path().join("local")), Some(home.clone()), None);
        assert_eq!(candidates.into_iter().find(|p| p.exists()), Some(native));
    }
}
