//! Bare-name helper lookup that never resolves against the working directory.
//!
//! `which` joins a relative PATH entry onto the working directory, and an empty
//! entry means the working directory itself. `where.exe` also searches the
//! working directory first. A helper planted in a project folder could then run
//! in place of the installed CLI. Lookups here keep only absolute PATH entries
//! and return absolute paths.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

/// Absolute PATH entries only. Relative entries, `.` and empty entries are dropped.
pub fn absolute_path_entries(path_var: &OsStr) -> Vec<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|entry| !entry.as_os_str().is_empty() && entry.is_absolute())
        .collect()
}

/// Join PATH entries into one value, keeping only absolute entries that can be joined.
pub fn join_absolute_path(entries: Vec<PathBuf>) -> String {
    let entries: Vec<PathBuf> = entries
        .into_iter()
        .filter(|entry| entry.is_absolute() && std::env::join_paths([entry]).is_ok())
        .collect();
    std::env::join_paths(entries)
        .map(|joined| joined.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Every absolute match for a bare helper name on the process PATH, in PATH order.
pub fn find_all_helpers(name: &str) -> Vec<PathBuf> {
    find_all_helpers_in(name, std::env::var_os("PATH").as_deref())
}

/// The first absolute match for a bare helper name on the process PATH.
pub fn find_helper(name: &str) -> Option<PathBuf> {
    find_all_helpers(name).into_iter().next()
}

/// Every absolute match for `name` in `path_var`, ignoring relative and empty entries.
pub fn find_all_helpers_in(name: &str, path_var: Option<&OsStr>) -> Vec<PathBuf> {
    if !is_bare_name(name) {
        return Vec::new();
    }
    let Some(path_var) = path_var else {
        return Vec::new();
    };
    // Relative and empty entries are dropped before `which` sees them, so no
    // candidate can be joined onto the working directory.
    let entries = absolute_path_entries(path_var);
    if entries.is_empty() {
        return Vec::new();
    }
    let Ok(joined) = std::env::join_paths(&entries) else {
        return Vec::new();
    };
    which::which_in_global(name, Some(joined))
        .map(|matches| matches.filter(|path| path.is_absolute()).collect())
        .unwrap_or_default()
}

fn is_bare_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE_NAME: &str = "codexbar-probe-helper";
    const PROBE_CHILD_ENV: &str = "CODEXBAR_HELPER_LOOKUP_PROBE_CHILD";
    const PROBE_CHILD_DONE: &str = "CODEXBAR_HELPER_LOOKUP_PROBE_DONE";

    fn probe_file_name() -> String {
        if cfg!(windows) {
            format!("{PROBE_NAME}.exe")
        } else {
            PROBE_NAME.to_string()
        }
    }

    fn plant_probe_helper(dir: &Path) -> PathBuf {
        let file = dir.join(probe_file_name());
        std::fs::write(&file, b"fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        file
    }

    #[test]
    fn absolute_helper_directory_is_found() {
        let dir = tempfile::tempdir().unwrap();
        let planted = plant_probe_helper(dir.path());
        let joined = std::env::join_paths([dir.path()]).unwrap();
        assert_eq!(
            find_all_helpers_in(PROBE_NAME, Some(&joined)),
            vec![planted]
        );
    }

    #[test]
    fn empty_path_finds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        plant_probe_helper(dir.path());
        assert!(find_all_helpers_in(PROBE_NAME, Some(OsStr::new(""))).is_empty());
        assert!(find_all_helpers_in(PROBE_NAME, None).is_empty());
    }

    #[test]
    fn joined_path_keeps_only_absolute_entries() {
        let absolute = std::env::temp_dir();
        let joined = join_absolute_path(vec![
            PathBuf::from("relative-bin"),
            PathBuf::new(),
            PathBuf::from("."),
            absolute.clone(),
        ]);
        assert_eq!(
            std::env::split_paths(&joined).collect::<Vec<_>>(),
            vec![absolute]
        );
    }

    #[test]
    fn absolute_entries_filter_drops_relative_and_empty() {
        let absolute = std::env::temp_dir();
        let joined = std::env::join_paths([absolute.clone()]).unwrap();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let raw = format!(
            "{}{sep}relative-bin{sep}{sep}.{sep}bin/tools",
            joined.to_string_lossy()
        );
        assert_eq!(absolute_path_entries(OsStr::new(&raw)), vec![absolute]);
        assert!(is_bare_name(PROBE_NAME));
        assert!(!is_bare_name("bin/codex"));
    }

    /// Re-runs this test in a child whose working directory holds a planted helper
    /// and whose PATH has only an empty entry, `.` and a relative directory.
    #[test]
    fn planted_helper_in_working_directory_is_not_chosen() {
        if std::env::var_os(PROBE_CHILD_ENV).is_some() {
            assert_eq!(
                find_helper(PROBE_NAME),
                None,
                "a helper in the working directory was chosen"
            );
            println!("{PROBE_CHILD_DONE}");
            return;
        }
        let working_dir = tempfile::tempdir().unwrap();
        plant_probe_helper(working_dir.path());
        let sep = if cfg!(windows) { ";" } else { ":" };
        let path_var = format!("{sep}.{sep}relative-bin{sep}");
        let test_name = std::thread::current()
            .name()
            .expect("test harness names this thread")
            .to_string();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test_name, "--nocapture", "--test-threads=1"])
            .current_dir(working_dir.path())
            .env(PROBE_CHILD_ENV, "1")
            .env("PATH", &path_var)
            .output()
            .expect("spawn probe child");
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains(PROBE_CHILD_DONE),
            "probe child failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
