//! Guard for `Provider::spawns_cli_child`. A provider whose product code can
//! start a child process must override the hook, so the refresh pool keeps its
//! slot until the child is done. The scan is std-only and reads the source tree.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const SPAWN_PATTERNS: &[&str] = &[
    "CommandRunner",
    "Command::new",
    "tokio::process",
    "portable_pty",
    "openpty",
    "forkpty",
    "spawn_pty",
    "TtyCommandRunner",
];

/// Providers that match a spawn pattern in product code but never start a child
/// from `fetch_usage`. Each entry needs its reason.
const ALLOWED_WITHOUT_OVERRIDE: &[(&str, &str)] = &[(
    "mistral",
    "detect_vibe_version runs only from Provider::detect_version, which no code calls; fetch_usage never reaches it",
)];

#[derive(Default)]
struct ProviderSource {
    spawn_files: Vec<String>,
    overrides_spawn_child: bool,
}

/// Source text of a file, skipped when its name mentions "test".
fn read_source(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    if name.contains("test") {
        return None;
    }
    fs::read_to_string(path).ok()
}

/// Product code only: the source with every `#[cfg(test)]` item removed. An
/// item whose first line ends in `{` drops lines up to the closing brace at its
/// own indent, which rustfmt guarantees, so braces inside strings and comments
/// don't matter. Any other item drops its first line only. Product code after
/// a test-only item stays in the result.
fn product_part(source: &str) -> String {
    let mut product = String::new();
    let mut pending_item = false;
    let mut test_block_end: Option<String> = None;
    for line in source.lines() {
        if let Some(end) = &test_block_end {
            if line.starts_with(end.as_str()) {
                test_block_end = None;
            }
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("#[cfg(test)]") {
            pending_item = true;
            continue;
        }
        if pending_item {
            if trimmed.starts_with("#[") {
                continue;
            }
            pending_item = false;
            if line.trim_end().ends_with('{') {
                let indent = &line[..line.len() - trimmed.len()];
                test_block_end = Some(format!("{indent}}}"));
            }
            continue;
        }
        product.push_str(line);
        product.push('\n');
    }
    product
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Scans every `<root>/<provider>/...` tree and keys the result by provider name.
fn scan(root: &Path) -> BTreeMap<String, ProviderSource> {
    let mut files = Vec::new();
    collect_rs_files(root, &mut files);
    let mut providers: BTreeMap<String, ProviderSource> = BTreeMap::new();
    for path in files {
        let Some(source) = read_source(&path) else {
            continue;
        };
        let product = product_part(&source);
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        let Some(provider) = relative
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .map(|c| c.trim_end_matches(".rs").to_string())
        else {
            continue;
        };
        let entry = providers.entry(provider).or_default();
        if SPAWN_PATTERNS
            .iter()
            .any(|pattern| product.contains(pattern))
        {
            entry.spawn_files.push(relative.display().to_string());
        }
        for (index, _) in product.match_indices("fn spawns_cli_child") {
            let signature: String = product[index..].chars().take(120).collect();
            let normalized = signature.split_whitespace().collect::<Vec<_>>().join(" ");
            if normalized.starts_with("fn spawns_cli_child(&self) -> bool { true }") {
                entry.overrides_spawn_child = true;
            }
        }
    }
    providers
}

/// Providers with a spawn pattern that neither override the hook nor sit on the allow list.
fn violations(providers: &BTreeMap<String, ProviderSource>) -> Vec<String> {
    providers
        .iter()
        .filter(|(name, source)| {
            !source.spawn_files.is_empty()
                && !source.overrides_spawn_child
                && !ALLOWED_WITHOUT_OVERRIDE
                    .iter()
                    .any(|(allowed, _)| *allowed == name.as_str())
        })
        .map(|(name, source)| format!("{name}: {}", source.spawn_files.join(", ")))
        .collect()
}

fn product_roots() -> Vec<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut roots = vec![manifest.join("src/providers")];
    let mut groups: Vec<PathBuf> = fs::read_dir(manifest.join("../provider-groups"))
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok().map(|e| e.path().join("src/providers")))
        .collect();
    groups.sort();
    roots.extend(groups);
    roots
}

#[test]
fn every_spawning_provider_overrides_spawns_cli_child_or_is_allowed() {
    let mut providers = BTreeMap::new();
    for root in product_roots() {
        for (name, source) in scan(&root) {
            let entry = providers
                .entry(name)
                .or_insert_with(ProviderSource::default);
            entry.spawn_files.extend(source.spawn_files);
            entry.overrides_spawn_child |= source.overrides_spawn_child;
        }
    }

    // Sanity: the scan sees a known spawning provider, so an empty result means the scan is broken.
    assert!(
        providers
            .get("alibabatokenplan")
            .is_some_and(|s| !s.spawn_files.is_empty()),
        "scan did not find alibabatokenplan's CommandRunner use"
    );

    let found = violations(&providers);
    assert!(
        found.is_empty(),
        "providers start child processes without spawns_cli_child: {found:?}"
    );

    for (name, _) in ALLOWED_WITHOUT_OVERRIDE {
        let stale = providers
            .get(*name)
            .is_none_or(|s| s.spawn_files.is_empty());
        assert!(
            !stale,
            "allow-list entry {name} no longer matches a spawn pattern; remove it"
        );
    }
}

#[test]
fn guard_flags_unguarded_spawns_and_ignores_test_only_code() {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("spawn_guard_fixture");
    fs::remove_dir_all(&root).ok();
    let write = |path: &str, text: &str| {
        let file = root.join(path);
        fs::create_dir_all(file.parent().expect("fixture parent")).expect("create fixture dir");
        fs::write(file, text).expect("write fixture");
    };
    write("alpha/mod.rs", "fn fetch() { Command::new(\"x\"); }\n");
    write(
        "beta/mod.rs",
        "impl P for B { fn spawns_cli_child(&self) -> bool { true } }\nfn f() { CommandRunner::new(); }\n",
    );
    write(
        "gamma/mod.rs",
        "fn fetch() {}\n#[cfg(test)]\nmod t { fn x() { Command::new(\"y\"); } }\n",
    );
    write("delta/mod.rs", "fn fetch() { Command::new(\"z\"); }\n");
    write("delta/mod_tests.rs", "fn x() { Command::new(\"z\"); }\n");

    write(
        "epsilon/mod.rs",
        "#[cfg(test)]\nmod tests {\n    fn sample() { let _ = \"{\"; }\n}\nfn fetch() { Command::new(\"e\"); }\n",
    );
    write(
        "zeta/mod.rs",
        "fn fetch() { Command::new(\"z\"); }\n#[cfg(test)]\nmod tests {\n    impl P for M { fn spawns_cli_child(&self) -> bool { true } }\n}\n",
    );

    let found = violations(&scan(&root));
    let names: Vec<&str> = found
        .iter()
        .filter_map(|line| line.split(':').next())
        .collect();
    assert_eq!(names, ["alpha", "delta", "epsilon", "zeta"], "{found:?}");
}
