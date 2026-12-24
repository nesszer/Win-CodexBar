//! Bare-name helper lookup that never resolves against the working directory.
//!
//! `which` joins a relative PATH entry onto the working directory, and an empty
//! entry means the working directory itself. `where.exe` also searches the
//! working directory first. A helper planted in a project folder could then run
//! in place of the installed CLI. Lookups here keep only absolute PATH entries
//! and return absolute paths.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

/// Absolute PATH entries only. Relative entries, `.` and empty entries are dropped.
pub fn absolute_path_entries(path_var: &OsStr) -> Vec<PathBuf> {
    std::env::split_paths(path_var)
        .filter(|entry| !entry.as_os_str().is_empty() && entry.is_absolute())
        .collect()
}

/// Join PATH entries into one value, keeping only absolute entries that can be joined.
///
/// The result stays an [`OsString`]. A non-Unicode directory is a real PATH entry, and
/// replacing it with a lossy string would point the child at a different directory.
pub fn join_absolute_path(entries: Vec<PathBuf>) -> OsString {
    let entries: Vec<PathBuf> = entries
        .into_iter()
        .filter(|entry| entry.is_absolute() && std::env::join_paths([entry]).is_ok())
        .collect();
    std::env::join_paths(entries).unwrap_or_default()
}

/// The first absolute match for a bare helper name on the process PATH.
pub fn find_helper(name: &str) -> Option<PathBuf> {
    find_helper_in(name, std::env::var_os("PATH").as_deref())
}

/// Every absolute match for a bare helper name on the process PATH, in PATH order.
/// Only a caller that tries each PATH hit in turn needs this (Codex npm shims).
pub fn find_all_helpers(name: &str) -> Vec<PathBuf> {
    find_all_helpers_in(name, std::env::var_os("PATH").as_deref())
}

/// The first absolute match for `name` in `path_var`. The search stops at the first PATH
/// directory that holds a match.
pub fn find_helper_in(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    if !is_bare_name(name) {
        return None;
    }
    absolute_path_entries(path_var?)
        .iter()
        .find_map(|dir| matches_in_dir(dir, name).into_iter().next())
}

/// Every absolute match for `name` in `path_var`, in PATH order. Relative and empty entries
/// are ignored.
pub fn find_all_helpers_in(name: &str, path_var: Option<&OsStr>) -> Vec<PathBuf> {
    if !is_bare_name(name) {
        return Vec::new();
    }
    let Some(path_var) = path_var else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in absolute_path_entries(path_var) {
        for path in matches_in_dir(&dir, name) {
            if !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found
}

/// Matches for `name` in one absolute directory. Each directory is searched on its own, so a
/// relative entry never reaches `which`.
fn matches_in_dir(dir: &Path, name: &str) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        // A name that already has an extension is checked as given, so `which` never probes
        // `name.ext.COM` and similar.
        if Path::new(name).extension().is_some() {
            let candidate = dir.join(name);
            return if candidate.is_file() {
                vec![candidate]
            } else {
                Vec::new()
            };
        }
    }
    let Ok(single) = std::env::join_paths([dir]) else {
        return Vec::new();
    };
    which::which_in_global(name, Some(single))
        // `which` on Windows accepts symlinks without checking their target, so a directory
        // symlink named like a program (`codex.exe`) would match. Keep only real files.
        .map(|matches| {
            matches
                .filter(|path| path.is_absolute() && path.is_file())
                .collect()
        })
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
    const PROBE_CHILD_DONE: &str = "CODEXBAR_HELPER_LOOKUP_PROBE_DONE";
    const PROBE_CHILD_ENV: &str = "CODEXBAR_HELPER_LOOKUP_PROBE_CHILD";
    const EMPTY_PATH_PROBE_CHILD_ENV: &str = "CODEXBAR_HELPER_LOOKUP_EMPTY_PATH_PROBE_CHILD";
    #[cfg(windows)]
    const PS_PROBE_CHILD_ENV: &str = "CODEXBAR_HELPER_LOOKUP_PS_PROBE_CHILD";
    /// Set to let the directory-symlink test skip where symlinks cannot be created.
    #[cfg(windows)]
    const SYMLINK_SKIP_ENV: &str = "CODEXBAR_ALLOW_SYMLINK_TEST_SKIP";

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

    /// Re-runs the current test in a child process with `cwd` as its working directory and
    /// `path_var` as its PATH. The child's copy of the test sees `env_key`, runs its checks and
    /// prints `PROBE_CHILD_DONE`. This parent asserts that it did.
    fn run_probe_child(env_key: &str, cwd: &Path, path_var: &str) {
        let test_name = std::thread::current()
            .name()
            .expect("test harness names this thread")
            .to_string();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test_name, "--nocapture", "--test-threads=1"])
            .current_dir(cwd)
            .env(env_key, "1")
            .env("PATH", path_var)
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
    fn find_helper_takes_the_first_path_directory_with_a_match() {
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let planted = plant_probe_helper(first.path());
        plant_probe_helper(second.path());
        let joined = std::env::join_paths([first.path(), second.path()]).unwrap();
        assert_eq!(find_helper_in(PROBE_NAME, Some(&joined)), Some(planted));
        assert_eq!(find_all_helpers_in(PROBE_NAME, Some(&joined)).len(), 2);
    }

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
        run_probe_child(
            PROBE_CHILD_ENV,
            working_dir.path(),
            &format!("{sep}.{sep}relative-bin{sep}"),
        );
    }

    /// An empty PATH must not turn into a search of the working directory.
    #[test]
    fn empty_path_does_not_search_the_working_directory() {
        if std::env::var_os(EMPTY_PATH_PROBE_CHILD_ENV).is_some() {
            assert_eq!(
                find_helper(PROBE_NAME),
                None,
                "a helper in the working directory was chosen for an empty PATH"
            );
            println!("{PROBE_CHILD_DONE}");
            return;
        }
        let working_dir = tempfile::tempdir().unwrap();
        plant_probe_helper(working_dir.path());
        run_probe_child(EMPTY_PATH_PROBE_CHILD_ENV, working_dir.path(), "");
    }

    /// Windows only, so it runs on the hosted Windows gate (CircleCI), not on the Linux box.
    /// The working directory holds a copy of this test binary named `powershell.exe`, and the
    /// child's PATH starts with `.`. The PowerShell path the app uses must be the System32 one,
    /// and PATH resolution must find nothing for `.`.
    #[cfg(windows)]
    #[test]
    fn powershell_path_ignores_a_copy_in_the_working_directory() {
        if std::env::var_os(PS_PROBE_CHILD_ENV).is_some() {
            let resolved = crate::updater::windows_powershell_path();
            let system_root =
                std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
            let expected = PathBuf::from(system_root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe");
            assert_eq!(resolved, expected);
            assert_eq!(find_helper("powershell.exe"), None);
            println!("{PROBE_CHILD_DONE}");
            return;
        }
        let working_dir = tempfile::tempdir().unwrap();
        std::fs::copy(
            std::env::current_exe().unwrap(),
            working_dir.path().join("powershell.exe"),
        )
        .unwrap();
        run_probe_child(PS_PROBE_CHILD_ENV, working_dir.path(), ".");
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

    /// A non-Unicode absolute directory must survive the join. A lossy string
    /// replacement would not compare equal to the original path.
    #[test]
    fn joined_path_keeps_a_non_unicode_absolute_entry() {
        let entry = non_unicode_absolute_dir();
        let joined = join_absolute_path(vec![PathBuf::from("relative-bin"), entry.clone()]);
        assert_eq!(
            std::env::split_paths(&joined).collect::<Vec<_>>(),
            vec![entry]
        );
    }

    fn non_unicode_absolute_dir() -> PathBuf {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::{OsStrExt, OsStringExt};
            let mut wide: Vec<u16> = std::env::temp_dir().as_os_str().encode_wide().collect();
            if !wide.ends_with(&[u16::from(b'\\')]) {
                wide.push(u16::from(b'\\'));
            }
            wide.extend("tool".encode_utf16());
            // An unpaired surrogate is not a path separator and is not Unicode.
            wide.push(0xD800);
            PathBuf::from(OsString::from_wide(&wide))
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::ffi::{OsStrExt, OsStringExt};
            let mut bytes = std::env::temp_dir().as_os_str().as_bytes().to_vec();
            if !bytes.ends_with(b"/") {
                bytes.push(b'/');
            }
            bytes.extend(b"tool");
            bytes.push(0xff);
            PathBuf::from(OsString::from_vec(bytes))
        }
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

    /// Windows only: a directory symlink named with a PATHEXT extension is not a program.
    /// `which` accepts the symlink without checking its target, so the match must be dropped.
    #[cfg(windows)]
    #[test]
    fn directory_symlink_named_like_a_program_is_not_a_helper() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real-dir");
        std::fs::create_dir(&target).unwrap();
        let link = dir.path().join(format!("{PROBE_NAME}.exe"));
        if let Err(err) = std::os::windows::fs::symlink_dir(&target, &link) {
            // Without the opt-in skip, a missing symlink privilege fails the test instead of
            // passing it with no assertion.
            assert!(
                std::env::var_os(SYMLINK_SKIP_ENV).is_some(),
                "cannot create a directory symlink here ({err}); enable developer mode or run \
                 elevated, or set {SYMLINK_SKIP_ENV}=1 to skip this test"
            );
            eprintln!("skipping: cannot create a directory symlink here: {err}");
            return;
        }
        let joined = std::env::join_paths([dir.path()]).unwrap();
        assert!(find_all_helpers_in(PROBE_NAME, Some(&joined)).is_empty());
        assert_eq!(find_helper_in(PROBE_NAME, Some(&joined)), None);
    }
}
