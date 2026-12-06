//! Canonical Codex CLI executable discovery.
//!
//! Keep install-layout knowledge here so login, provider version detection, and
//! TTY launching do not drift into separate path lists.

use std::path::{Path, PathBuf};

use crate::host::helper_lookup::{find_all_helpers, is_launchable_file};

/// Locate the Codex CLI for shell integrations that need to reopen a session.
///
/// PATH hits and known install locations are tried in order. An npm `codex.cmd`
/// shim whose native payload is missing is skipped, so the next candidate wins.
pub fn locate_codex_binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CODEX_BINARY")
        .map(PathBuf::from)
        .filter(|path| is_launchable_file(path))
    {
        return Some(path);
    }
    first_usable_candidate(find_all_helpers("codex"))
        .or_else(|| first_usable_candidate(known_candidates()))
        .or_else(desktop_package_binary)
}

/// The first candidate that is an absolute, existing file and not a broken npm shim.
fn first_usable_candidate(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|candidate| {
        if !candidate.is_absolute() || !is_launchable_file(candidate) {
            return false;
        }
        if is_broken_npm_shim(candidate) {
            tracing::debug!(path = %candidate.display(), "Skipping broken npm codex.cmd shim");
            return false;
        }
        true
    })
}

/// Platform packages and their native payload triples. Node resolves the platform
/// package from npm's `codex.js` launcher, so either Windows target can be the one
/// installed.
const NPM_CODEX_PLATFORM_PACKAGES: [(&str, &str); 2] = [
    ("@openai/codex-win32-x64", "x86_64-pc-windows-msvc"),
    ("@openai/codex-win32-arm64", "aarch64-pc-windows-msvc"),
];

/// True when `path` is npm's `codex.cmd` launcher and its `codex.js` launcher or
/// native Windows payload is missing. Other `.cmd` shims (pnpm, Volta, custom
/// wrappers) are never reported as broken. Only the filesystem is read; no
/// process is started.
fn is_broken_npm_shim(path: &Path) -> bool {
    let is_cmd = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd"));
    if !is_cmd {
        return false;
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let normalized = text.replace('/', "\\").to_ascii_lowercase();
    if !normalized.contains("node_modules\\@openai\\codex\\bin\\codex.js") {
        return false;
    }
    let Some(shim_dir) = path.parent() else {
        return false;
    };
    let package = shim_dir.join("node_modules").join("@openai").join("codex");
    let launcher_present = package.join("bin").join("codex.js").is_file();
    !(launcher_present && npm_native_payload_present(shim_dir, &package))
}

/// Whether npm's native Codex payload exists for either Windows target. The
/// platform package may be nested under the Codex package or hoisted next to the
/// shim; the Codex package's own `vendor` directory is the fallback Node uses.
/// Both `vendor/<triple>/bin` and the legacy `vendor/<triple>/codex` layout count.
fn npm_native_payload_present(shim_dir: &Path, package: &Path) -> bool {
    NPM_CODEX_PLATFORM_PACKAGES
        .iter()
        .any(|(platform_package, triple)| {
            [
                package.join("node_modules").join(platform_package),
                shim_dir.join("node_modules").join(platform_package),
                package.to_path_buf(),
            ]
            .iter()
            .any(|root| {
                let vendor = root.join("vendor").join(triple);
                vendor.join("bin").join("codex.exe").is_file()
                    || vendor.join("codex").join("codex.exe").is_file()
            })
        })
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

#[cfg(test)]
mod npm_shim_tests {
    use super::*;

    const NPM_SHIM_TEXT: &str = "@ECHO off\r\nSET dp0=%~dp0\r\n\"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n";

    fn write_file(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"fixture").unwrap();
    }

    fn write_npm_shim(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let shim = dir.join("codex.cmd");
        std::fs::write(&shim, NPM_SHIM_TEXT).unwrap();
        shim
    }

    #[test]
    fn npm_shim_without_any_package_is_broken() {
        let root = tempfile::tempdir().unwrap();
        let shim = write_npm_shim(&root.path().join("npm"));
        assert!(is_broken_npm_shim(&shim));
    }

    #[test]
    fn npm_shim_with_launcher_but_no_native_payload_is_broken() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_file(&dir.join("node_modules/@openai/codex/bin/codex.js"));
        assert!(is_broken_npm_shim(&shim));
    }

    #[test]
    fn complete_hoisted_npm_shim_is_accepted() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_file(&dir.join("node_modules/@openai/codex/bin/codex.js"));
        write_file(&dir.join(
            "node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe",
        ));
        assert!(!is_broken_npm_shim(&shim));
    }

    #[test]
    fn complete_nested_and_legacy_npm_layouts_are_accepted() {
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("nested");
        let nested_shim = write_npm_shim(&nested);
        write_file(&nested.join("node_modules/@openai/codex/bin/codex.js"));
        write_file(&nested.join(
            "node_modules/@openai/codex/node_modules/@openai/codex-win32-arm64/vendor/aarch64-pc-windows-msvc/bin/codex.exe",
        ));
        assert!(!is_broken_npm_shim(&nested_shim));

        let legacy = root.path().join("legacy");
        let legacy_shim = write_npm_shim(&legacy);
        write_file(&legacy.join("node_modules/@openai/codex/bin/codex.js"));
        write_file(
            &legacy
                .join("node_modules/@openai/codex/vendor/x86_64-pc-windows-msvc/codex/codex.exe"),
        );
        assert!(!is_broken_npm_shim(&legacy_shim));
    }

    #[test]
    fn other_cmd_shims_are_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("pnpm");
        std::fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("codex.cmd");
        std::fs::write(&shim, "@ECHO off\r\n\"%~dp0\\..\\other\\codex.exe\" %*\r\n").unwrap();
        assert!(!is_broken_npm_shim(&shim));
    }

    #[test]
    fn broken_npm_shim_is_skipped_for_a_working_later_candidate() {
        let root = tempfile::tempdir().unwrap();
        let broken_shim = write_npm_shim(&root.path().join("broken"));
        let working = root.path().join("working").join("codex.exe");
        write_file(&working);
        assert_eq!(
            first_usable_candidate(vec![broken_shim, working.clone()]),
            Some(working)
        );
    }
}
