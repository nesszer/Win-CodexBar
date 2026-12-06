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
    // candidate can be joined onto the working directory. Each directory is
    // searched on its own so the results stay in PATH order.
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in absolute_path_entries(path_var) {
        let Ok(single) = std::env::join_paths([&dir]) else {
            continue;
        };
        let matches: Vec<PathBuf> = which::which_in_global(name, Some(single))
            .map(|matches| matches.filter(|path| path.is_absolute()).collect())
            .unwrap_or_default();
        let matches = if matches.is_empty() {
            alias_candidates(&dir, name)
        } else {
            matches
        };
        for path in matches {
            if !found.contains(&path) {
                found.push(path);
            }
        }
    }
    found
}

/// Windows file names a bare helper name can take: the name with each PATHEXT extension.
#[cfg(windows)]
fn executable_file_names(name: &str) -> Vec<String> {
    let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    pathext
        .split(';')
        .map(str::trim)
        .filter(|ext| ext.starts_with('.'))
        .map(|ext| format!("{name}{ext}"))
        .collect()
}

/// Alias fallback for one absolute PATH directory, used only where `which` found nothing
/// there. App Execution Aliases in `%LOCALAPPDATA%\Microsoft\WindowsApps` are zero-byte
/// reparse points. which 7.0.3 checks existence with `symlink_metadata` on Windows, so this
/// fallback normally adds nothing; it keeps the alias rule explicit. Off Windows it is skipped,
/// because which checks the execute bit there and a plain file must not pass.
#[cfg(windows)]
fn alias_candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    existing_entries(dir, &executable_file_names(name))
}

#[cfg(not(windows))]
fn alias_candidates(_dir: &Path, _name: &str) -> Vec<PathBuf> {
    Vec::new()
}

/// Entries in `dir` named by `names` that `symlink_metadata` can read and that are not
/// directories. Symlinks are not followed, so a dangling link still counts.
#[cfg(any(windows, test))]
fn existing_entries(dir: &Path, names: &[String]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|file| dir.join(file))
        .filter(|path| is_launchable_file(path))
        .collect()
}

/// True when `path` is a launchable file entry: `symlink_metadata` reads it and it is not a
/// directory. Symlinks are not followed, so an App Execution Alias or a dangling link counts.
/// Use this where `Path::exists` or `is_file` would follow the link and reject an alias.
pub(crate) fn is_launchable_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_dir())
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

    #[cfg(any(unix, windows))]
    fn make_dangling_link(path: &Path) -> bool {
        let target = path.with_file_name("codexbar-no-such-target");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&target, path);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&target, path);
        made.is_ok()
    }

    /// An alias stand-in: a link whose target is missing, like a zero-byte App Execution Alias.
    /// `metadata` fails on it, `symlink_metadata` succeeds, so it must still be listed.
    #[cfg(any(unix, windows))]
    #[test]
    fn dangling_alias_entry_is_listed_without_following_it() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join(probe_file_name());
        if !make_dangling_link(&link) {
            eprintln!("skipped: this session cannot create symlinks");
            return;
        }
        assert_eq!(
            existing_entries(dir.path(), &[probe_file_name()]),
            vec![link]
        );
    }

    #[test]
    fn directory_named_like_a_helper_is_not_an_alias() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(PROBE_NAME)).unwrap();
        assert!(existing_entries(dir.path(), &[PROBE_NAME.to_string()]).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn dangling_alias_is_found_by_the_helper_search() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join(probe_file_name());
        if !make_dangling_link(&link) {
            eprintln!("skipped: this session cannot create symlinks");
            return;
        }
        let joined = std::env::join_paths([dir.path()]).unwrap();
        assert_eq!(find_all_helpers_in(PROBE_NAME, Some(&joined)), vec![link]);
    }

    #[test]
    fn launchable_file_accepts_a_regular_file_and_rejects_a_directory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("plain-helper");
        std::fs::write(&file, b"fixture").unwrap();
        let folder = dir.path().join("folder-helper");
        std::fs::create_dir(&folder).unwrap();
        assert!(is_launchable_file(&file));
        assert!(!is_launchable_file(&folder));
        assert!(!is_launchable_file(&dir.path().join("missing-helper")));
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn launchable_file_accepts_a_dangling_alias_stand_in() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("dangling-helper");
        if !make_dangling_link(&link) {
            eprintln!("skipped: this session cannot create symlinks");
            return;
        }
        assert!(
            !link.exists(),
            "the link must dangle for this test to mean anything"
        );
        assert!(is_launchable_file(&link));
    }

    /// Windows only, so it runs on the hosted Windows gate (CircleCI), not on the Linux box.
    /// A copy of this test binary named `whoami.exe` sits in the working directory. A bare
    /// `Command::new("whoami")` must still run System32's `whoami.exe`, so both help outputs
    /// match. If the copy ran, the harness output would differ.
    #[cfg(windows)]
    #[test]
    fn bare_command_name_does_not_run_a_copy_in_the_working_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::copy(
            std::env::current_exe().unwrap(),
            dir.path().join("whoami.exe"),
        )
        .unwrap();
        let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let system_whoami = PathBuf::from(system_root)
            .join("System32")
            .join("whoami.exe");
        let bare = std::process::Command::new("whoami")
            .arg("/?")
            .current_dir(dir.path())
            .output()
            .expect("run bare whoami");
        let absolute = std::process::Command::new(&system_whoami)
            .arg("/?")
            .current_dir(dir.path())
            .output()
            .expect("run System32 whoami");
        assert!(
            !absolute.stdout.is_empty(),
            "System32 whoami printed nothing"
        );
        assert_eq!(bare.stdout, absolute.stdout);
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
