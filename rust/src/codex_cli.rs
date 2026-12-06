//! Canonical Codex CLI executable discovery.
//!
//! Keep install-layout knowledge here so login, provider version detection, and
//! TTY launching do not drift into separate path lists.

use std::path::{Path, PathBuf};

use crate::host::helper_lookup::find_all_helpers;

/// Locate the Codex CLI for shell integrations that need to reopen a session.
///
/// PATH hits and known install locations are tried in order. An npm `codex.cmd`
/// shim whose native payload is missing is skipped, so the next candidate wins.
pub fn locate_codex_binary() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("CODEX_BINARY")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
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
        if !candidate.is_absolute() || !candidate.is_file() {
            return false;
        }
        if is_broken_npm_shim(candidate) {
            tracing::debug!(path = %candidate.display(), "Skipping broken npm codex.cmd shim");
            return false;
        }
        true
    })
}

/// npm's launcher line in `codex.cmd`, lowercased with `` separators, as
/// `is_broken_npm_shim` compares it.
const NPM_SHIM_LAUNCHER_LINE: &str = r#""%dp0%\node_modules\@openai\codex\bin\codex.js""#;

/// The architecture of the operating system, not of this app build. On ARM64 Windows an x64 app
/// can run beside a native ARM64 Node, so the app's own target is not enough to judge a shim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HostArch {
    X64,
    Arm64,
    Unknown,
}

/// Reads the OS architecture from the environment. PROCESSOR_ARCHITEW6432 holds the native
/// architecture of a WOW64 process; otherwise PROCESSOR_ARCHITECTURE is read.
fn host_os_arch() -> HostArch {
    host_arch_from_env(|key| std::env::var(key).ok())
}

fn host_arch_from_env(var: impl Fn(&str) -> Option<String>) -> HostArch {
    let value = var("PROCESSOR_ARCHITEW6432").or_else(|| var("PROCESSOR_ARCHITECTURE"));
    match value.map(|value| value.to_ascii_uppercase()).as_deref() {
        Some("AMD64") => HostArch::X64,
        Some("ARM64") => HostArch::Arm64,
        _ => HostArch::Unknown,
    }
}

/// The platform package and native payload triple for each Windows architecture npm ships.
const NPM_CODEX_TARGETS: [(&str, &str, HostArch); 2] = [
    (
        "@openai/codex-win32-x64",
        "x86_64-pc-windows-msvc",
        HostArch::X64,
    ),
    (
        "@openai/codex-win32-arm64",
        "aarch64-pc-windows-msvc",
        HostArch::Arm64,
    ),
];

/// The targets whose payload can satisfy a shim on an OS of this architecture. Node follows
/// `process.arch`, and an ARM64 OS also runs x64 Node; an x64 OS runs only x64 Node. An unknown
/// OS architecture accepts every known target.
fn npm_targets_for(os: HostArch) -> Vec<(&'static str, &'static str)> {
    NPM_CODEX_TARGETS
        .iter()
        .filter(|(_, _, arch)| match os {
            HostArch::X64 => *arch == HostArch::X64,
            HostArch::Arm64 | HostArch::Unknown => true,
        })
        .map(|(package, triple, _)| (*package, *triple))
        .collect()
}

/// True when `path` is npm's own `codex.cmd` shim and its `codex.js` launcher or native payload
/// is missing. Only npm's exact launcher line is judged. pnpm, Yarn, Volta and custom shims are
/// never reported as broken, whatever they point at. Only the filesystem is read; no process is
/// started.
fn is_broken_npm_shim(path: &Path) -> bool {
    is_broken_npm_shim_on(path, host_os_arch())
}

fn is_broken_npm_shim_on(path: &Path, os: HostArch) -> bool {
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
    if !normalized.contains(NPM_SHIM_LAUNCHER_LINE) {
        return false;
    }
    let Some(shim_dir) = path.parent() else {
        return false;
    };
    let package = shim_dir.join("node_modules").join("@openai").join("codex");
    let launcher = package.join("bin").join("codex.js");
    if !launcher.exists() {
        return true;
    }
    // A launcher that exists but cannot be read is not judged broken.
    let Ok(launcher_text) = std::fs::read_to_string(&launcher) else {
        return false;
    };
    !npm_native_payload_present(
        shim_dir,
        &package,
        &npm_targets_for(os),
        npm_layout(&launcher_text),
    )
}

/// How npm's `codex.js` lays out the payload, read from the launcher with whitespace removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NpmLayout {
    /// `<triple>/bin/codex.exe`, found through the platform package. `legacy_fallback` also
    /// accepts `<triple>/codex/codex.exe` when the launcher keeps a legacy path.
    Current { legacy_fallback: bool },
    /// The monolithic launcher: `<package>/vendor/<triple>/codex/codex.exe` only.
    Legacy,
}

fn npm_layout(launcher_text: &str) -> NpmLayout {
    // npm splits its path.join(...) over several lines, so whitespace is removed before matching.
    let compact: String = launcher_text
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let current =
        compact.contains("targetTriple,\"bin\"") || compact.contains("targetTriple,'bin'");
    if current {
        NpmLayout::Current {
            legacy_fallback: compact.contains("constlegacyPath=legacyBinaryPath(vendorRoot);"),
        }
    } else {
        NpmLayout::Legacy
    }
}

/// Whether a payload for one of `targets` exists where `codex.js` looks for it.
/// A legacy launcher reads only its own package's vendor folder. A current launcher resolves
/// `<platform package>/package.json` from its own folder: first under the Codex package, then in
/// the shim's `node_modules` (hoisted), and reads `vendor/<triple>/bin/codex.exe` there. When
/// neither resolves, it reads the Codex package's own `vendor` folder.
fn npm_native_payload_present(
    shim_dir: &Path,
    package: &Path,
    targets: &[(&str, &str)],
    layout: NpmLayout,
) -> bool {
    targets
        .iter()
        .any(|&(platform_package, triple)| match layout {
            NpmLayout::Legacy => package
                .join("vendor")
                .join(triple)
                .join("codex")
                .join("codex.exe")
                .is_file(),
            NpmLayout::Current { legacy_fallback } => {
                let resolved = [
                    package.join("node_modules").join(platform_package),
                    shim_dir.join("node_modules").join(platform_package),
                ]
                .into_iter()
                .find(|root| root.join("package.json").is_file());
                let vendor = resolved
                    .unwrap_or_else(|| package.to_path_buf())
                    .join("vendor");
                let mut dirs = vec!["bin"];
                if legacy_fallback {
                    dirs.push("codex");
                }
                dirs.iter()
                    .any(|dir| vendor.join(triple).join(dir).join("codex.exe").is_file())
            }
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
    const X64_PACKAGE: &str = "@openai/codex-win32-x64";
    const X64_TRIPLE: &str = "x86_64-pc-windows-msvc";
    const ARM64_PACKAGE: &str = "@openai/codex-win32-arm64";
    const ARM64_TRIPLE: &str = "aarch64-pc-windows-msvc";

    /// The current launcher, split over lines as npm 0.163 ships it. It builds
    /// vendor/<triple>/bin/codex.exe.
    const CURRENT_JS: &str = r#"const codexExecutable = path.join(
    vendorRoot,
    targetTriple,
    "bin",
    codexBinaryName,
);
"#;
    /// The legacy launcher, which builds vendor/<triple>/codex/codex.exe.
    const LEGACY_JS: &str = r#"const codexExecutable = path.join(
    vendorRoot,
    targetTriple,
    "codex",
    codexBinaryName,
);
"#;

    fn write_file(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"fixture").unwrap();
    }

    /// A platform package root with package.json and vendor/<triple>/bin/codex.exe.
    fn write_platform_package(root: &Path, triple: &str) {
        write_file(&root.join("package.json"));
        write_file(
            &root
                .join("vendor")
                .join(triple)
                .join("bin")
                .join("codex.exe"),
        );
    }

    fn write_launcher_text(shim_dir: &Path, text: &str) {
        let launcher = shim_dir
            .join("node_modules")
            .join("@openai")
            .join("codex")
            .join("bin")
            .join("codex.js");
        std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
        std::fs::write(launcher, text).unwrap();
    }

    fn write_launcher(shim_dir: &Path) {
        write_launcher_text(shim_dir, CURRENT_JS);
    }

    fn write_npm_shim(dir: &Path) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let shim = dir.join("codex.cmd");
        std::fs::write(&shim, NPM_SHIM_TEXT).unwrap();
        shim
    }

    fn package_dir(shim_dir: &Path) -> PathBuf {
        shim_dir.join("node_modules").join("@openai").join("codex")
    }

    #[test]
    fn npm_shim_without_any_package_is_broken() {
        let root = tempfile::tempdir().unwrap();
        let shim = write_npm_shim(&root.path().join("npm"));
        assert!(is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    #[test]
    fn npm_shim_with_launcher_but_no_native_payload_is_broken() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        assert!(is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    #[test]
    fn complete_hoisted_npm_shim_for_x64_is_accepted() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        write_platform_package(&dir.join("node_modules").join(X64_PACKAGE), X64_TRIPLE);
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    #[test]
    fn complete_nested_npm_shim_for_x64_is_accepted() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("nested");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        write_platform_package(
            &package_dir(&dir).join("node_modules").join(X64_PACKAGE),
            X64_TRIPLE,
        );
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    #[test]
    fn arm64_only_payload_is_healthy_on_an_arm64_os() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        write_platform_package(&dir.join("node_modules").join(ARM64_PACKAGE), ARM64_TRIPLE);
        assert!(!is_broken_npm_shim_on(&shim, HostArch::Arm64));
    }

    #[test]
    fn arm64_only_payload_is_broken_on_an_x64_os() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        write_platform_package(&dir.join("node_modules").join(ARM64_PACKAGE), ARM64_TRIPLE);
        assert!(is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    #[test]
    fn x64_node_payload_is_healthy_on_an_arm64_os() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        write_platform_package(&dir.join("node_modules").join(X64_PACKAGE), X64_TRIPLE);
        assert!(!is_broken_npm_shim_on(&shim, HostArch::Arm64));
    }

    #[test]
    fn unknown_os_architecture_accepts_any_known_payload() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        write_platform_package(&dir.join("node_modules").join(ARM64_PACKAGE), ARM64_TRIPLE);
        assert!(!is_broken_npm_shim_on(&shim, HostArch::Unknown));
    }

    #[test]
    fn os_architecture_is_read_from_the_environment() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(
            host_arch_from_env(env(&[("PROCESSOR_ARCHITECTURE", "ARM64")])),
            HostArch::Arm64
        );
        assert_eq!(
            host_arch_from_env(env(&[
                ("PROCESSOR_ARCHITECTURE", "x86"),
                ("PROCESSOR_ARCHITEW6432", "AMD64")
            ])),
            HostArch::X64
        );
        assert_eq!(host_arch_from_env(env(&[])), HostArch::Unknown);
    }

    /// The legacy layout, with the platform package present next to the shim, does not count
    /// that package. The package's own vendor codex payload is what Node runs.
    #[test]
    fn legacy_launcher_with_its_own_payload_is_healthy_even_with_a_platform_package() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher_text(&dir, LEGACY_JS);
        write_platform_package(&dir.join("node_modules").join(X64_PACKAGE), X64_TRIPLE);
        write_file(
            &package_dir(&dir)
                .join("vendor")
                .join(X64_TRIPLE)
                .join("codex")
                .join("codex.exe"),
        );
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    #[test]
    fn legacy_launcher_ignores_a_platform_package_without_its_own_payload() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher_text(&dir, LEGACY_JS);
        write_platform_package(&dir.join("node_modules").join(X64_PACKAGE), X64_TRIPLE);
        assert!(is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    /// npm's older layout: a legacy launcher and the vendor/<triple>/codex payload, no platform
    /// package. The launcher builds that path, so the install works and is not broken.
    #[test]
    fn legacy_codex_js_with_legacy_payload_is_healthy() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher_text(&dir, LEGACY_JS);
        write_file(
            &package_dir(&dir)
                .join("vendor")
                .join(X64_TRIPLE)
                .join("codex")
                .join("codex.exe"),
        );
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    /// The current launcher builds bin/codex.exe, so a legacy folder alone is broken.
    #[test]
    fn current_codex_js_with_only_legacy_payload_is_broken() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        write_file(
            &package_dir(&dir)
                .join("vendor")
                .join(X64_TRIPLE)
                .join("codex")
                .join("codex.exe"),
        );
        assert!(is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    /// A current launcher that keeps a legacyPath fallback accepts the legacy folder too.
    #[test]
    fn current_codex_js_with_legacy_fallback_accepts_legacy_payload() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher_text(
            &dir,
            &format!("{CURRENT_JS}\nconst legacyPath = legacyBinaryPath(vendorRoot);"),
        );
        write_file(
            &package_dir(&dir)
                .join("vendor")
                .join(X64_TRIPLE)
                .join("codex")
                .join("codex.exe"),
        );
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    /// The multi-line launcher with the platform package installed next to the shim.
    #[test]
    fn current_multiline_codex_js_with_platform_payload_is_healthy() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        write_launcher(&dir);
        write_platform_package(&dir.join("node_modules").join(X64_PACKAGE), X64_TRIPLE);
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    /// A launcher that exists but cannot be read is not judged broken.
    #[test]
    fn unreadable_codex_js_is_not_broken() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("npm");
        let shim = write_npm_shim(&dir);
        std::fs::create_dir_all(dir.join("node_modules/@openai/codex/bin/codex.js")).unwrap();
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
    }

    #[test]
    fn pnpm_and_other_cmd_shims_are_never_broken() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("pnpm");
        std::fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("codex.cmd");
        std::fs::write(
            &shim,
            "@ECHO off\r\n\"%~dp0\\..\\.pnpm\\@openai+codex@1.0.0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n",
        )
        .unwrap();
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
        std::fs::write(&shim, "@ECHO off\r\n\"%~dp0\\..\\other\\codex.exe\" %*\r\n").unwrap();
        assert!(!is_broken_npm_shim_on(&shim, HostArch::X64));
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
