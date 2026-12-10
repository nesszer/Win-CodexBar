//! Claude history through symlinked roots and nested directory links (U85-015).
//!
//! Upstream #4985 resolves a symlinked `projects` root, counts aliases of one
//! directory once, and does not traverse nested directory links. Directory
//! links are junctions on Windows, which need no symlink privilege.

use super::*;

fn write_project(projects: PathBuf, rows: &[String]) -> PathBuf {
    let project = projects.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("session.jsonl"), rows.join("\n") + "\n").unwrap();
    projects
}

/// Upstream `row(env:day:id:input:)`: one priced Sonnet 4.5 request.
fn swap_row(timestamp: &str, id: &str, input: u64) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{timestamp}","requestId":"request-{id}","message":{{"id":"{id}","model":"claude-sonnet-4-5-20250929","usage":{{"input_tokens":{input},"output_tokens":10}}}}}}"#
    )
}

/// Aggregate `roots` the way the summary scan does.
fn scan_roots(roots: &[PathBuf]) -> (CostSummary, u32) {
    let scanner = CostScanner::new(1);
    let cutoff = Utc::now() - Duration::days(1);
    let mut seen = HashSet::new();
    let mut pricing = ClaudeScanPricingResolver::default();
    let mut summary = CostSummary::default();
    let read_failures = scanner.walk_claude_roots(roots, &cutoff, None, &mut |path| {
        let result = scan_claude_file_with_pricing(
            path,
            &cutoff,
            &mut seen,
            None,
            &mut pricing,
            &mut ClaudeIncompleteTracker::default(),
            |row| {
                assert!(add_claude_record_to_summary(&mut summary, row));
            },
        );
        assert!(result.is_complete(), "{result:?}");
    });
    (summary, read_failures)
}

/// Transcript files the walk hands to the scanner for `roots`.
fn visited_files(roots: &[PathBuf]) -> usize {
    let scanner = CostScanner::new(1);
    let cutoff = Utc::now() - Duration::days(1);
    let mut files = 0usize;
    scanner.walk_claude_roots(roots, &cutoff, None, &mut |_| files += 1);
    files
}

/// Makes `link` an alias of the directory `target`. Windows uses a junction,
/// which needs no symlink privilege, so a junction that cannot be made fails
/// the test there. Elsewhere it returns false when the link cannot be made, and
/// the caller skips the test rather than pass without the link.
fn make_dir_link(link: &Path, target: &Path) -> bool {
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        // cmd's `mklink /J` starts in milliseconds; a PowerShell `New-Item`
        // per link took seconds each on loaded CI.
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "mklink /J {} failed: {} {}",
            link.display(),
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
        true
    }
}

fn timestamp() -> String {
    Utc::now().to_rfc3339()
}

#[test]
fn nested_directory_links_are_not_traversed() {
    let home = tempfile::tempdir().unwrap();
    let projects = write_project(
        home.path().join("projects"),
        &[swap_row(&timestamp(), "inside", 123)],
    );
    let outside = write_project(
        home.path().join("outside"),
        &[swap_row(&timestamp(), "outside", 999)],
    );
    if !make_dir_link(&projects.join("nested-link"), &outside) {
        eprintln!("skipped: cannot create a directory link");
        return;
    }

    let (summary, read_failures) = scan_roots(std::slice::from_ref(&projects));
    assert_eq!(read_failures, 0);
    assert_eq!(summary.input_tokens, 123);
    assert_eq!(visited_files(&[projects]), 1);
}

#[test]
fn symlinked_project_root_scans_history_once() {
    let home = tempfile::tempdir().unwrap();
    let physical = write_project(
        home.path().join("physical").join("projects"),
        &[swap_row(&timestamp(), "root", 123)],
    );
    // No ~/.claude, so the default root is the ~/.config/claude link.
    let config_root = home.path().join(".config").join("claude");
    if !make_dir_link(&config_root.join("projects"), &physical) {
        eprintln!("skipped: cannot create a directory link");
        return;
    }
    // A claude-swap home aliasing the same history must not count it twice.
    let shared = home
        .path()
        .join(".claude-swap-backup")
        .join("sessions")
        .join("1-shared")
        .join("projects");
    if !make_dir_link(&shared, &physical) {
        eprintln!("skipped: cannot create a directory link");
        return;
    }

    let roots = claude_roots::claude_projects_roots(None, Some(home.path()));
    assert_eq!(roots.paths.len(), 1, "{:?}", roots.paths);
    assert_eq!(roots.read_failures, 0);
    assert!(roots.has_possible_roots());
    assert_eq!(
        std::fs::canonicalize(&roots.paths[0]).unwrap(),
        std::fs::canonicalize(&physical).unwrap()
    );
    assert_eq!(visited_files(&roots.paths), 1);

    let (summary, read_failures) = scan_roots(&roots.paths);
    assert_eq!(read_failures, 0);
    assert_eq!(summary.input_tokens, 123);
}

#[test]
fn symlinked_config_dir_works_for_explicit_and_account_roots() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("config");
    write_project(
        config.join("projects"),
        &[swap_row(&timestamp(), "config", 321)],
    );
    let link = home.path().join("linked-config");
    if !make_dir_link(&link, &config) {
        eprintln!("skipped: cannot create a directory link");
        return;
    }

    let roots = claude_roots::claude_projects_roots(link.to_str(), Some(home.path()));
    assert_eq!(roots.paths, vec![link.join("projects")]);
    assert_eq!(roots.read_failures, 0);
    let (summary, read_failures) = scan_roots(&roots.paths);
    assert_eq!(read_failures, 0);
    assert_eq!(summary.input_tokens, 321);

    let account = claude_roots::claude_account_projects_roots(&link);
    assert_eq!(account.paths, vec![link.join("projects")]);
    assert_eq!(account.read_failures, 0);
    let (summary, read_failures) = scan_roots(&account.paths);
    assert_eq!(read_failures, 0);
    assert_eq!(summary.input_tokens, 321);
}
