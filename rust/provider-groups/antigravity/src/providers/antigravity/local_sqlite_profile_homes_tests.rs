//! Additional Gemini profile homes: a conversation copied into a second home
//! must count once, while distinct conversations in each home stay separate.

use super::super::local_history;
use super::tests::valid_turn_blob;
use super::*;
use rusqlite::params;

fn write_conversation(root: &Path, name: &str, rows: &[(i64, Vec<u8>)]) {
    fs::create_dir_all(root).unwrap();
    let conn = Connection::open(root.join(format!("{name}.db"))).unwrap();
    conn.execute("CREATE TABLE gen_metadata(idx INTEGER, data BLOB)", [])
        .unwrap();
    for (idx, blob) in rows {
        conn.execute(
            "INSERT INTO gen_metadata(idx, data) VALUES(?1, ?2)",
            params![idx, blob],
        )
        .unwrap();
    }
}

fn complete_summary(roots: &[PathBuf], identity: SessionIdentity) -> LocalTokenHistorySummary {
    match summarize_with_identity(roots, Utc::now(), 30, identity, &CustomPricing::default()) {
        SQLiteScan::Summary(summary) => summary,
        _ => panic!("supported databases should produce a summary"),
    }
}

fn conversation_roots(home: &Path) -> Vec<PathBuf> {
    super::database_roots(&home.join(".gemini")).to_vec()
}

fn summarize_homes(home: &Path, additional: &[String]) -> LocalTokenHistorySummary {
    let homes = local_history::gemini_home_directories(home, None, additional);
    let roots = local_history::configured_database_roots_from_values(home, None, additional);
    let identity = if homes.len() > 1 {
        SessionIdentity::FileStem
    } else {
        SessionIdentity::Path
    };
    match summarize_with_identity(&roots, Utc::now(), 30, identity, &CustomPricing::default()) {
        SQLiteScan::Summary(summary) => summary,
        SQLiteScan::NoDatabases | SQLiteScan::Unsupported => LocalTokenHistorySummary::default(),
    }
}

fn write_session_database(orca_root: &Path, session: &str, name: &str, rows: &[(i64, Vec<u8>)]) {
    write_conversation(&orca_root.join(session).join("conversations"), name, rows);
}

fn make_dir_symlink(link: &Path, target: &Path) -> bool {
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link).is_ok()
    }
}

fn require_dir_symlink(link: &Path, target: &Path) -> bool {
    let made = make_dir_symlink(link, target);
    if !made && std::env::var_os("CI").is_some() {
        panic!("cannot create directory symlink at {}", link.display());
    }
    made
}

#[test]
fn copied_conversation_across_homes_counts_once_by_file_stem() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let rows = [(1_i64, valid_turn_blob(100, timestamp))];
    let primary = conversation_roots(&dir.path().join("primary"));
    let profile = conversation_roots(&dir.path().join("profile"));
    write_conversation(&primary[0], "conv-a", &rows);
    write_conversation(&profile[0], "conv-a", &rows);

    let single = complete_summary(&primary, SessionIdentity::FileStem);
    let union = [primary.clone(), profile.clone()].concat();
    let summary = complete_summary(&union, SessionIdentity::FileStem);

    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert!(single.total_tokens > 0);
    assert_eq!(summary.total_tokens, single.total_tokens);
    assert_eq!(summary.session_count, 1);
}

#[test]
fn copied_conversation_keeps_rows_the_copy_adds() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let first = valid_turn_blob(100, timestamp);
    let second = valid_turn_blob(300, timestamp);
    let primary = conversation_roots(&dir.path().join("primary"));
    let profile = conversation_roots(&dir.path().join("profile"));
    write_conversation(&primary[0], "conv-a", &[(1, first.clone())]);
    write_conversation(&profile[0], "conv-a", &[(1, first), (2, second)]);

    // The profile copy is a superset of the primary copy, so the union must
    // equal the profile alone rather than the sum of both.
    let profile_alone = complete_summary(&profile, SessionIdentity::FileStem);
    let union = [primary.clone(), profile.clone()].concat();
    let summary = complete_summary(&union, SessionIdentity::FileStem);

    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(summary.total_tokens, profile_alone.total_tokens);
    assert_eq!(summary.session_count, 1);
}

#[test]
fn conflicting_copies_across_homes_are_withheld() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let primary = conversation_roots(&dir.path().join("primary"));
    let profile = conversation_roots(&dir.path().join("profile"));
    write_conversation(
        &primary[0],
        "conv-a",
        &[(1, valid_turn_blob(100, timestamp))],
    );
    write_conversation(
        &profile[0],
        "conv-a",
        &[(1, valid_turn_blob(200, timestamp))],
    );

    let union = [primary, profile].concat();
    let summary = complete_summary(&union, SessionIdentity::FileStem);

    // Two copies that disagree on one row cannot publish either total.
    assert_ne!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(summary.total_tokens, 0);
}

#[test]
fn distinct_conversations_in_two_homes_are_both_counted() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let primary = conversation_roots(&dir.path().join("primary"));
    let profile = conversation_roots(&dir.path().join("profile"));
    write_conversation(
        &primary[0],
        "conv-a",
        &[(1, valid_turn_blob(100, timestamp))],
    );
    write_conversation(
        &profile[0],
        "conv-b",
        &[(1, valid_turn_blob(200, timestamp))],
    );

    let primary_alone = complete_summary(&primary, SessionIdentity::FileStem);
    let profile_alone = complete_summary(&profile, SessionIdentity::FileStem);
    let union = [primary, profile].concat();
    let summary = complete_summary(&union, SessionIdentity::FileStem);

    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(
        summary.total_tokens,
        primary_alone.total_tokens + profile_alone.total_tokens
    );
    assert_eq!(summary.session_count, 2);
}

#[test]
fn missing_home_roots_contribute_nothing_and_stay_complete() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let primary = conversation_roots(&dir.path().join("primary"));
    let missing = conversation_roots(&dir.path().join("missing"));
    write_conversation(
        &primary[0],
        "conv-a",
        &[(1, valid_turn_blob(100, timestamp))],
    );

    let alone = complete_summary(&primary, SessionIdentity::FileStem);
    let union = [primary, missing].concat();
    let summary = complete_summary(&union, SessionIdentity::FileStem);

    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(summary.total_tokens, alone.total_tokens);
}

#[test]
fn same_stem_in_a_different_relative_root_is_not_a_copy_across_homes() {
    // A copy keeps its relative root (profile/antigravity-cli/conversations
    // mirrors primary/antigravity-cli/conversations) and dedupes; the same stem
    // under another relative root is a separate conversation, as it is in one home.
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let rows = [(1_i64, valid_turn_blob(100, timestamp))];
    let primary = conversation_roots(&dir.path().join("primary"));
    let profile = conversation_roots(&dir.path().join("profile"));
    write_conversation(&primary[0], "conv-a", &rows);
    write_conversation(&profile[0], "conv-a", &rows);
    write_conversation(&profile[1], "conv-a", &rows);

    let one_conversation = complete_summary(&primary[..1], SessionIdentity::FileStem);
    let union = [primary, profile].concat();
    let summary = complete_summary(&union, SessionIdentity::FileStem);

    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(summary.session_count, 2);
    assert_eq!(summary.total_tokens, one_conversation.total_tokens * 2);
}

#[test]
fn path_identity_still_keeps_same_named_databases_in_one_home_distinct() {
    // Single-home default: the reader keys sessions by full path, so a same-named
    // database in another root of the same home is a different session.
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let home = conversation_roots(&dir.path().join("home"));
    write_conversation(&home[0], "conv-a", &[(1, valid_turn_blob(100, timestamp))]);
    write_conversation(&home[1], "conv-a", &[(1, valid_turn_blob(200, timestamp))]);

    let summary = complete_summary(&home, SessionIdentity::Path);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(summary.session_count, 2);
}

#[test]
fn acp_conversations_root_counts_a_selected_profile_copy_once() {
    // T3 Code stores conversations in antigravity-acp/conversations (index 3).
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let rows = [(1_i64, valid_turn_blob(100, timestamp))];
    let primary = conversation_roots(&dir.path().join("primary"));
    let profile = conversation_roots(&dir.path().join("profile"));
    write_conversation(&profile[3], "acp-session", &rows);

    let profile_alone = complete_summary(&profile, SessionIdentity::FileStem);
    assert_eq!(profile_alone.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(profile_alone.session_count, 1);
    assert!(profile_alone.total_tokens > 0);

    // The same ACP conversation copied into the primary home is one conversation.
    write_conversation(&primary[3], "acp-session", &rows);
    let union = [primary, profile].concat();
    let summary = complete_summary(&union, SessionIdentity::FileStem);

    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(summary.session_count, 1);
    assert_eq!(summary.total_tokens, profile_alone.total_tokens);
}

#[test]
fn orca_sessions_history_requires_selection_and_counts_each_session() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let blob = valid_turn_blob(100, timestamp);
    let home = dir.path().join("home");
    let primary = conversation_roots(&home);
    write_conversation(&primary[0], "primary", &[(1, blob.clone())]);

    let orca = dir.path().join("orca").join("agy-sessions");
    write_session_database(&orca, "one", "first", &[(1, blob.clone())]);

    let primary_only = summarize_homes(&home, &[]);
    assert_eq!(primary_only.total_tokens, 187);
    assert_eq!(primary_only.coverage, LocalHistoryCoverage::Complete);

    let additional = vec![orca.to_string_lossy().into_owned()];
    let selected = summarize_homes(&home, &additional);
    assert_eq!(selected.total_tokens, 374);
    assert_eq!(selected.coverage, LocalHistoryCoverage::Complete);

    write_session_database(&orca, "two", "second", &[(1, blob.clone())]);
    let two_sessions = summarize_homes(&home, &additional);
    assert_eq!(two_sessions.total_tokens, 561);
    assert_eq!(two_sessions.coverage, LocalHistoryCoverage::Complete);

    // Selecting one session folder reads only that session.
    let single = summarize_homes(&home, &[orca.join("one").to_string_lossy().into_owned()]);
    assert_eq!(single.total_tokens, 374);
    assert_eq!(single.coverage, LocalHistoryCoverage::Complete);

    // Default homes stay unchanged.
    assert_eq!(summarize_homes(&home, &[]).total_tokens, 187);
}

#[test]
fn orca_sessions_keep_same_named_databases_distinct_per_session() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let blob = valid_turn_blob(100, timestamp);
    let home = dir.path().join("home");
    let primary = conversation_roots(&home);
    write_conversation(&primary[0], "primary", &[(1, blob.clone())]);

    let orca = dir.path().join("orca").join("agy-sessions");
    write_session_database(&orca, "one", "shared", &[(1, blob.clone())]);
    write_session_database(&orca, "two", "shared", &[(1, blob.clone())]);

    let summary = summarize_homes(&home, &[orca.to_string_lossy().into_owned()]);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(summary.total_tokens, 561);
    assert_eq!(summary.session_count, 3);
}

#[test]
fn orca_sessions_selected_through_symlink_alias_are_read_once() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let blob = valid_turn_blob(100, timestamp);
    let home = dir.path().join("home");
    let primary = conversation_roots(&home);
    write_conversation(&primary[0], "primary", &[(1, blob.clone())]);

    let orca = dir.path().join("orca").join("agy-sessions");
    write_session_database(&orca, "one", "first", &[(1, blob.clone())]);
    let alias = dir.path().join("orca-history");
    if !require_dir_symlink(&alias, &orca) {
        return;
    }
    let selected = summarize_homes(&home, &[alias.to_string_lossy().into_owned()]);
    assert_eq!(selected.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(selected.total_tokens, 374);

    // A link named agy-sessions keeps the Orca layout name of its target.
    let storage = dir.path().join("storage");
    write_session_database(&storage, "one", "first", &[(1, blob.clone())]);
    let linked_root = dir.path().join("linked").join("agy-sessions");
    if !require_dir_symlink(&linked_root, &storage) {
        return;
    }
    let selected = summarize_homes(&home, &[linked_root.to_string_lossy().into_owned()]);
    assert_eq!(selected.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(selected.total_tokens, 374);
}

#[test]
fn orca_hidden_and_aliased_sessions_are_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let blob = valid_turn_blob(100, timestamp);
    let home = dir.path().join("home");
    let orca = dir.path().join("orca").join("agy-sessions");
    write_session_database(&orca, "one", "first", &[(1, blob.clone())]);
    let hidden = orca.join(".hidden");
    write_conversation(
        &hidden.join("conversations"),
        "excluded",
        &[(1, blob.clone())],
    );

    let hidden_only = summarize_homes(&home, &[hidden.to_string_lossy().into_owned()]);
    assert_eq!(hidden_only.coverage, LocalHistoryCoverage::Unavailable);
    assert_eq!(hidden_only.total_tokens, 0);

    // The selected agy-sessions folder skips hidden sessions.
    let root_report = summarize_homes(&home, &[orca.to_string_lossy().into_owned()]);
    assert_eq!(root_report.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(root_report.total_tokens, 187);

    let alias = orca.join("alias");
    if !require_dir_symlink(&alias, &orca.join("one")) {
        return;
    }
    let aliased = summarize_homes(&home, &[alias.to_string_lossy().into_owned()]);
    assert_eq!(aliased.coverage, LocalHistoryCoverage::Unavailable);
    assert_eq!(aliased.total_tokens, 0);
}

#[test]
fn orca_linked_conversations_directory_marks_history_partial() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let blob = valid_turn_blob(100, timestamp);
    let home = dir.path().join("home");
    let primary = conversation_roots(&home);
    write_conversation(&primary[0], "primary", &[(1, blob.clone())]);

    let orca = dir.path().join("orca").join("agy-sessions");
    write_session_database(&orca, "one", "first", &[(1, blob.clone())]);
    let hidden = orca.join(".hidden");
    write_conversation(
        &hidden.join("conversations"),
        "excluded",
        &[(1, blob.clone())],
    );
    let linked = orca.join("linked");
    fs::create_dir_all(&linked).unwrap();
    if !require_dir_symlink(&linked.join("conversations"), &hidden.join("conversations")) {
        return;
    }

    let report = summarize_homes(&home, &[orca.to_string_lossy().into_owned()]);
    assert_eq!(report.coverage, LocalHistoryCoverage::Partial);
    assert_eq!(report.total_tokens, 374);
    assert!(report.lower_bound);

    let linked_only = summarize_homes(&home, &[linked.to_string_lossy().into_owned()]);
    assert_eq!(linked_only.coverage, LocalHistoryCoverage::Partial);
    assert_eq!(linked_only.total_tokens, 187);
}

#[test]
fn orca_session_discovery_shares_the_directory_entry_budget() {
    let dir = tempfile::tempdir().unwrap();
    let timestamp = u64::try_from(Utc::now().timestamp()).unwrap();
    let blob = valid_turn_blob(100, timestamp);
    let orca = dir.path().join("agy-sessions");
    write_session_database(&orca, "one", "first", &[(1, blob)]);

    let mut budget = Budget::new();
    budget.directory_entries = MAX_DIRECTORY_ENTRIES - 1;
    let (paths, complete) = discover_databases(std::slice::from_ref(&orca), &mut budget);
    assert!(budget.exhausted);
    assert!(!complete);
    assert!(paths.is_empty());
}
