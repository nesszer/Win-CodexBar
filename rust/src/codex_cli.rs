//! Canonical Codex CLI executable discovery.
//!
//! Keep install-layout knowledge here so login, provider version detection, and
//! TTY launching do not drift into separate path lists.

use std::path::{Path, PathBuf};

/// Locate the Codex CLI for shell integrations that need to reopen a session.
pub fn locate_codex_binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CODEX_BINARY")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Some(path);
    }
    if let Ok(path) = which::which("codex") {
        return Some(path);
    }

    known_candidates()
        .into_iter()
        .find(|candidate| candidate.is_file())
        .or_else(desktop_package_binary)
}

fn known_candidates() -> Vec<PathBuf> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join("AppData")
                .join("Local")
        });
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
    let desktop_bin = local_app_data.join("OpenAI").join("Codex").join("bin");

    let mut candidates = vec![
        desktop_bin.join("codex.exe"),
        home.join(".bun").join("bin").join("codex.exe"),
        local_app_data
            .join("Microsoft")
            .join("WindowsApps")
            .join("codex.exe"),
        local_app_data
            .join("Programs")
            .join("codex")
            .join("codex.exe"),
    ];
    candidates.extend(versioned_binaries(&desktop_bin));

    if let Some(roaming) = dirs::config_dir().or_else(dirs::data_dir) {
        candidates.push(roaming.join("npm").join("codex.cmd"));
        candidates.push(
            roaming
                .join("fnm")
                .join("aliases")
                .join("default")
                .join("codex.cmd"),
        );
    }
    candidates
}

fn versioned_binaries(root: &Path) -> Vec<PathBuf> {
    let mut binaries: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("codex.exe"))
        .filter(|path| path.is_file())
        .collect();
    binaries.sort_by_key(|path| {
        std::cmp::Reverse(path.metadata().and_then(|meta| meta.modified()).ok())
    });
    binaries
}

/// Codex's MSIX package family. Full names look like
/// `OpenAI.Codex_<version>_<arch>__<publisherhash>`.
#[cfg(any(windows, test))]
const CODEX_PACKAGE_PREFIX: &str = "OpenAI.Codex_";

/// Per-user AppModel registry key. Each subkey is a package full name with a
/// `PackageRootFolder` string value holding its install folder.
#[cfg(windows)]
const APPMODEL_PACKAGES_KEY: &str = r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages";

/// Pick the newest Codex desktop package whose `app\resources\codex.exe` exists.
/// `entries` holds `(package full name, package root folder)` pairs. Packages with
/// a missing or malformed version are skipped; an older package is used when the
/// newest one has no CLI.
#[cfg(any(windows, test))]
fn newest_codex_package_binary(
    entries: impl IntoIterator<Item = (String, PathBuf)>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut packages: Vec<(Vec<u64>, PathBuf)> = entries
        .into_iter()
        .filter_map(|(full_name, root)| {
            let version = strip_prefix_ignore_ascii_case(&full_name, CODEX_PACKAGE_PREFIX)?
                .split('_')
                .next()?;
            Some((parse_package_version(version)?, root))
        })
        .collect();
    packages.sort_by(|a, b| b.0.cmp(&a.0));
    packages
        .iter()
        .map(|(_, root)| codex_exe_in(root))
        .find(|candidate| exists(candidate))
}

/// Package identity comparisons are case-insensitive on Windows, so match the
/// family prefix (including its trailing `_`) without regard to ASCII case.
#[cfg(any(windows, test))]
fn strip_prefix_ignore_ascii_case<'a>(name: &'a str, prefix: &str) -> Option<&'a str> {
    let head = name.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &name[prefix.len()..])
}

/// Parse a dot-separated version such as `26.10.1.0`. Each part is a number, so
/// `26.10.1` sorts above `26.9.0`. Empty or non-numeric parts give None.
#[cfg(any(windows, test))]
fn parse_package_version(version: &str) -> Option<Vec<u64>> {
    version
        .split('.')
        .map(|part| part.parse::<u64>().ok())
        .collect()
}

#[cfg(any(windows, test))]
fn codex_exe_in(package_root: &Path) -> PathBuf {
    package_root.join("app").join("resources").join("codex.exe")
}

/// Read `(package full name, PackageRootFolder)` for every per-user package whose
/// full name starts with `prefix`. Reads the registry only and starts no process.
#[cfg(windows)]
fn package_roots(prefix: &str) -> Vec<(String, PathBuf)> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let Ok(packages) = RegKey::predef(HKEY_CURRENT_USER).open_subkey(APPMODEL_PACKAGES_KEY) else {
        return Vec::new();
    };
    packages
        .enum_keys()
        .filter_map(Result::ok)
        .filter(|name| strip_prefix_ignore_ascii_case(name, prefix).is_some())
        .filter_map(|name| {
            let root: String = packages
                .open_subkey(&name)
                .ok()?
                .get_value("PackageRootFolder")
                .ok()?;
            Some((name, PathBuf::from(root)))
        })
        .collect()
}

#[cfg(windows)]
fn desktop_package_binary() -> Option<PathBuf> {
    newest_codex_package_binary(package_roots(CODEX_PACKAGE_PREFIX), |path| path.is_file())
}

#[cfg(not(windows))]
fn desktop_package_binary() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_versioned_desktop_cli_and_ignores_incomplete_updates() {
        let root = tempfile::tempdir().unwrap();
        let installed = root.path().join("hash with spaces");
        std::fs::create_dir(&installed).unwrap();
        std::fs::write(installed.join("codex.exe"), b"fixture").unwrap();
        std::fs::create_dir(root.path().join("incomplete")).unwrap();
        std::fs::write(root.path().join("unrelated"), b"fixture").unwrap();
        assert_eq!(
            versioned_binaries(root.path()),
            vec![installed.join("codex.exe")]
        );
        assert!(versioned_binaries(&root.path().join("missing")).is_empty());
    }

    fn pkg(full_name: &str) -> (String, PathBuf) {
        (full_name.to_string(), PathBuf::from("pkgs").join(full_name))
    }

    fn root_of(full_name: &str) -> PathBuf {
        PathBuf::from("pkgs").join(full_name)
    }

    #[test]
    fn newest_codex_package_orders_versions_numerically() {
        let entries = vec![
            pkg("OpenAI.Codex_26.9.0_x64__abc"),
            pkg("OpenAI.Codex_26.10.1_x64__abc"),
            pkg("OpenAI.Codex_26.2.0_x64__abc"),
        ];
        assert_eq!(
            newest_codex_package_binary(entries, |_| true),
            Some(codex_exe_in(&root_of("OpenAI.Codex_26.10.1_x64__abc")))
        );
    }

    #[test]
    fn newest_codex_package_matches_the_family_name_in_any_case() {
        let entries = vec![
            pkg("openai.codex_26.10.1.0_x64__abcdefghjkmnp"),
            pkg("OPENAI.CODEXHELPER_99.0.0_x64__abc"),
        ];
        assert_eq!(
            newest_codex_package_binary(entries, |_| true),
            Some(codex_exe_in(&root_of(
                "openai.codex_26.10.1.0_x64__abcdefghjkmnp"
            )))
        );
        assert_eq!(
            strip_prefix_ignore_ascii_case("OpenAI.Cod", "OpenAI.Codex_"),
            None
        );
        assert_eq!(
            strip_prefix_ignore_ascii_case("ÖpenAI.Codex_1", "OpenAI.Codex_"),
            None
        );
    }

    #[test]
    fn newest_codex_package_ignores_other_packages() {
        let entries = vec![
            pkg("Microsoft.WindowsCalculator_11.2607.0.0_x64__8wekyb3d8bbwe"),
            pkg("OpenAI.CodexHelper_99.0.0.0_x64__abc"),
            pkg("OpenAI.Codex_26.9.0_x64__abc"),
        ];
        assert_eq!(
            newest_codex_package_binary(entries, |_| true),
            Some(codex_exe_in(&root_of("OpenAI.Codex_26.9.0_x64__abc")))
        );
        assert_eq!(
            newest_codex_package_binary(
                vec![pkg(
                    "Microsoft.WindowsCalculator_11.2607.0.0_x64__8wekyb3d8bbwe"
                )],
                |_| true
            ),
            None
        );
        assert_eq!(newest_codex_package_binary(Vec::new(), |_| true), None);
    }

    #[test]
    fn newest_codex_package_skips_missing_exe_for_older_package() {
        let newer = codex_exe_in(&root_of("OpenAI.Codex_26.10.1_x64__abc"));
        let older = root_of("OpenAI.Codex_26.9.0_x64__abc");
        let entries = vec![
            pkg("OpenAI.Codex_26.10.1_x64__abc"),
            pkg("OpenAI.Codex_26.9.0_x64__abc"),
        ];
        let found = newest_codex_package_binary(entries, |path| path.starts_with(&older));
        assert_eq!(found, Some(codex_exe_in(&older)));
        assert_ne!(found, Some(newer));
    }

    #[test]
    fn newest_codex_package_skips_malformed_versions_without_panicking() {
        let entries = vec![
            pkg("OpenAI.Codex_abc_x64__abc"),
            pkg("OpenAI.Codex__x64__abc"),
            pkg("OpenAI.Codex_26..1_x64__abc"),
            pkg("OpenAI.Codex_99999999999999999999999.0_x64__abc"),
            pkg("OpenAI.Codex_"),
            pkg("OpenAI.Codex_26.9.0_x64__abc"),
        ];
        assert_eq!(
            newest_codex_package_binary(entries, |_| true),
            Some(codex_exe_in(&root_of("OpenAI.Codex_26.9.0_x64__abc")))
        );
        assert_eq!(
            newest_codex_package_binary(vec![pkg("OpenAI.Codex_abc_x64__abc")], |_| true),
            None
        );
    }

    #[test]
    fn parse_package_version_requires_numeric_dot_separated_parts() {
        assert_eq!(parse_package_version("26.10.1.0"), Some(vec![26, 10, 1, 0]));
        assert_eq!(parse_package_version(""), None);
        assert_eq!(parse_package_version("26..1"), None);
        assert_eq!(parse_package_version("26.x"), None);
    }

    #[cfg(windows)]
    #[test]
    fn package_roots_returns_nothing_for_unknown_prefix() {
        assert!(package_roots("NoSuchVendor.NoSuchPackage_").is_empty());
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "needs an installed Store package"]
    fn package_roots_reads_installed_store_package_from_registry() {
        let roots = package_roots("Microsoft.DesktopAppInstaller_");
        assert!(
            !roots.is_empty(),
            "no Microsoft.DesktopAppInstaller entry under the AppModel repository key"
        );
        for (name, root) in &roots {
            assert!(name.starts_with("Microsoft.DesktopAppInstaller_"));
            assert!(root.is_dir(), "{name} -> {}", root.display());
        }
    }
}
