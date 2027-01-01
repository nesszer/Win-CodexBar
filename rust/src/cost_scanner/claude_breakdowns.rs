//! Per-session and per-project Claude rows (upstream #5026).
//!
//! The rows are built during the same de-duplicated transcript walk as the
//! Claude total, so every counted row lands in exactly one session and one
//! project and the groups sum to the native total. A session keeps its first
//! recorded working directory as its project; transcripts are walked with
//! files before directories, so a parent transcript records that cwd before
//! the session's subagent files do. Pi/OMP-compatible rows merged into the
//! Claude summary have no native session: they fold into the unnamed project
//! only, matching upstream's single "Unknown project" row.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use super::ClaudeUsageRecord;
use super::claude_scan::checked_add_finite;

/// Display name for sessions and Pi/OMP-merged rows without a project path.
const UNKNOWN_PROJECT_NAME: &str = "Unknown project";

/// Token and cost totals for one group of Claude rows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaudeUsageTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Cache creation plus cache read tokens; Claude reports cache
    /// separately from input (same rule as `ModelTokenCounts::total_with_separate_cache`).
    pub cache_tokens: u64,
    pub cost_usd: f64,
    pub requests: u32,
    /// Requests whose model had no known price. Their fallback-priced cost
    /// still adds to `cost_usd`, so the report marks the row partial.
    pub unpriced_requests: u32,
}

impl ClaudeUsageTotals {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_tokens)
    }

    fn add_record(&mut self, record: &ClaudeUsageRecord) {
        self.input_tokens = self.input_tokens.saturating_add(record.input);
        self.output_tokens = self.output_tokens.saturating_add(record.output);
        self.cache_tokens = self
            .cache_tokens
            .saturating_add(record.cache_create)
            .saturating_add(record.cache_read);
        self.requests = self.requests.saturating_add(1);
        // A known model can still produce no cost (a non-finite price); that
        // row is unpriced too. A real `Some(0.0)` stays priced.
        if !record.pricing_known || record.cost.is_none() {
            self.unpriced_requests = self.unpriced_requests.saturating_add(1);
        }
        self.add_cost(record.cost.unwrap_or(0.0));
    }

    fn merge(&mut self, other: &ClaudeUsageTotals) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cache_tokens = self.cache_tokens.saturating_add(other.cache_tokens);
        self.requests = self.requests.saturating_add(other.requests);
        self.unpriced_requests = self
            .unpriced_requests
            .saturating_add(other.unpriced_requests);
        self.add_cost(other.cost_usd);
    }

    /// Folds one standalone Pi session's totals into the unattributed bucket.
    fn add_pi_session(&mut self, totals: &crate::pi_session_cost::PiUsageTotals) {
        self.input_tokens = self.input_tokens.saturating_add(totals.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(totals.output_tokens);
        self.cache_tokens = self
            .cache_tokens
            .saturating_add(totals.cache_read_tokens)
            .saturating_add(totals.cache_write_tokens);
        self.requests = self.requests.saturating_add(totals.requests);
        self.unpriced_requests = self
            .unpriced_requests
            .saturating_add(totals.unpriced_requests);
        self.add_cost(totals.cost_usd);
    }

    /// Adds `cost` while the group's total stays finite, the same checked
    /// rule the headline summary applies. A sum that leaves the finite
    /// range cannot be displayed, so the group's requests count as unpriced
    /// and the report prints the cost as unavailable.
    fn add_cost(&mut self, cost: f64) {
        if !checked_add_finite(&mut self.cost_usd, cost) {
            self.unpriced_requests = self.requests;
        }
    }
}

/// One native Claude conversation (session id).
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeSessionBreakdown {
    pub session_id: String,
    /// The session's first recorded working directory. `None` when no
    /// counted row carried one.
    pub cwd: Option<String>,
    /// Model ids, highest cost first (ties by name).
    pub models: Vec<String>,
    /// Newest counted row timestamp.
    pub last_activity: Option<DateTime<Utc>>,
    pub totals: ClaudeUsageTotals,
}

/// One Claude project: the sessions that share a first-recorded working
/// directory. `path` is `None` for sessions without a cwd and for
/// Pi/OMP-compatible merged usage.
#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeProjectBreakdown {
    pub path: Option<String>,
    pub totals: ClaudeUsageTotals,
}

impl ClaudeProjectBreakdown {
    /// Last path component of the working directory, or the unnamed label.
    pub fn name(&self) -> String {
        match self.path.as_deref() {
            Some(path) => folder_name(path, PATH_SEPARATORS),
            None => UNKNOWN_PROJECT_NAME.to_string(),
        }
    }
}

/// Path separators of the platform that wrote the transcript cwd. A
/// backslash separates on Windows but is a literal filename character in a
/// POSIX path.
const PATH_SEPARATORS: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };

fn folder_name(path: &str, separators: &[char]) -> String {
    path.trim_end_matches(separators)
        .rsplit(separators)
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
        .to_string()
}

/// Trims a transcript cwd for project identity: surrounding whitespace and
/// trailing separators go; a bare drive root such as `C:\` keeps its
/// separator.
fn normalize_project_path(raw: &str) -> String {
    normalize_project_path_with(raw, PATH_SEPARATORS)
}

fn normalize_project_path_with(raw: &str, separators: &[char]) -> String {
    let trimmed = raw.trim();
    let without = trimmed.trim_end_matches(separators);
    if without.is_empty() || without.ends_with(':') {
        trimmed.to_string()
    } else {
        without.to_string()
    }
}

/// Session rows under construction, with the cost each model contributed.
#[derive(Debug)]
struct SessionAccumulator {
    session: ClaudeSessionBreakdown,
    model_costs: HashMap<String, f64>,
}

/// Accumulates per-session rows across transcript files.
#[derive(Debug, Default)]
pub struct ClaudeBreakdowns {
    sessions: HashMap<String, SessionAccumulator>,
    /// Pi/OMP-compatible usage merged into the Claude totals. It has no
    /// native session, so it lands in the unnamed project only.
    unattributed: ClaudeUsageTotals,
}

impl ClaudeBreakdowns {
    /// Folds one counted, de-duplicated usage record into its session. The
    /// first recorded cwd wins for the session's project.
    pub(super) fn add_record(&mut self, record: &ClaudeUsageRecord) {
        let Some(session_id) = record.session_id.as_deref() else {
            return;
        };
        let accumulator = match self.sessions.get_mut(session_id) {
            Some(accumulator) => accumulator,
            None => self
                .sessions
                .entry(session_id.to_string())
                .or_insert_with(|| SessionAccumulator {
                    session: ClaudeSessionBreakdown {
                        session_id: session_id.to_string(),
                        cwd: None,
                        models: Vec::new(),
                        last_activity: None,
                        totals: ClaudeUsageTotals::default(),
                    },
                    model_costs: HashMap::new(),
                }),
        };
        if accumulator.session.cwd.is_none()
            && let Some(cwd) = record.cwd.as_deref()
        {
            accumulator.session.cwd = Some(normalize_project_path(cwd));
        }
        accumulator.session.last_activity = accumulator.session.last_activity.max(record.timestamp);
        accumulator.session.totals.add_record(record);
        let model_cost = if let Some(total) = accumulator.model_costs.get_mut(record.model.as_str())
        {
            total
        } else {
            accumulator
                .model_costs
                .entry(record.model.clone())
                .or_insert(0.0)
        };
        *model_cost += record.cost.unwrap_or(0.0);
    }

    /// Folds one Pi/OMP-compatible session's totals into the unnamed project.
    pub(super) fn add_unattributed_pi(&mut self, totals: &crate::pi_session_cost::PiUsageTotals) {
        self.unattributed.add_pi_session(totals);
    }

    /// Session rows (newest activity first, then id) and project rows (cost,
    /// then tokens, then name). Both partition the rows that were recorded;
    /// unattributed Pi/OMP usage joins the unnamed project.
    pub fn into_rows(self) -> (Vec<ClaudeSessionBreakdown>, Vec<ClaudeProjectBreakdown>) {
        let mut sessions: Vec<ClaudeSessionBreakdown> = self
            .sessions
            .into_values()
            .map(|mut accumulator| {
                let mut models: Vec<(String, f64)> = accumulator.model_costs.into_iter().collect();
                models.sort_by(|lhs, rhs| rhs.1.total_cmp(&lhs.1).then_with(|| lhs.0.cmp(&rhs.0)));
                accumulator.session.models = models.into_iter().map(|(model, _)| model).collect();
                accumulator.session
            })
            .collect();
        sessions.sort_by(|lhs, rhs| {
            rhs.last_activity
                .cmp(&lhs.last_activity)
                .then_with(|| rhs.session_id.cmp(&lhs.session_id))
        });

        // Project rows stay in first-seen order. `project_index` maps each project
        // identity (the cwd, Unicode case-insensitive on Windows; "" for sessions
        // without one) to its row, so each lookup is O(1) instead of a scan.
        let mut projects: Vec<ClaudeProjectBreakdown> = Vec::new();
        let mut project_index: HashMap<String, usize> = HashMap::new();
        for session in &sessions {
            let key = project_key(session.cwd.as_deref());
            match project_index.get(&key) {
                Some(&index) => projects[index].totals.merge(&session.totals),
                None => {
                    project_index.insert(key, projects.len());
                    projects.push(ClaudeProjectBreakdown {
                        path: session.cwd.clone(),
                        totals: session.totals.clone(),
                    });
                }
            }
        }
        if self.unattributed.requests > 0 {
            match project_index.get("") {
                Some(&index) => projects[index].totals.merge(&self.unattributed),
                None => projects.push(ClaudeProjectBreakdown {
                    path: None,
                    totals: self.unattributed.clone(),
                }),
            }
        }
        projects.sort_by(|lhs, rhs| {
            rhs.totals
                .cost_usd
                .total_cmp(&lhs.totals.cost_usd)
                .then_with(|| rhs.totals.total_tokens().cmp(&lhs.totals.total_tokens()))
                .then_with(|| lhs.name().cmp(&rhs.name()))
        });
        (sessions, projects)
    }
}

fn project_key(cwd: Option<&str>) -> String {
    match cwd {
        Some(path) if cfg!(windows) => format!("path:{}", windows_path_key(path)),
        Some(path) => format!("path:{path}"),
        None => String::new(),
    }
}

/// Windows project identity: `/` and `\` are the same separator, so slashes
/// fold to backslashes before the case fold. Only the key changes; the
/// displayed path keeps its original spelling.
fn windows_path_key(path: &str) -> String {
    windows_case_key(&path.replace('/', "\\"))
}

/// Folds a path the way Windows compares names: each character maps on its
/// own to its single-character uppercase form, so `σ` and `ς` both become
/// `Σ`. Characters whose uppercase is longer (`ß` → `SS`) stay as they are,
/// as in the file system's uppercase table.
fn windows_case_key(path: &str) -> String {
    path.chars()
        .map(|ch| {
            let mut upper = ch.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(single), None) => single,
                _ => ch,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(cost: Option<f64>, pricing_known: bool) -> ClaudeUsageRecord {
        ClaudeUsageRecord {
            model: "claude-sonnet-4-6".to_string(),
            pricing_known,
            timestamp: None,
            dedup_key: None,
            input: 10,
            output: 5,
            cache_create: 0,
            cache_read: 0,
            cost,
            session_id: None,
            cwd: None,
        }
    }

    #[test]
    fn a_known_model_without_a_cost_counts_as_unpriced() {
        let mut totals = ClaudeUsageTotals::default();
        totals.add_record(&record(None, true));
        totals.add_record(&record(Some(0.0), true));
        assert_eq!(totals.requests, 2);
        assert_eq!(totals.unpriced_requests, 1);
        assert_eq!(totals.cost_usd, 0.0);
    }

    #[test]
    fn a_cost_sum_that_overflows_marks_the_group_unavailable() {
        let mut breakdowns = ClaudeBreakdowns::default();
        for seconds in [1, 2] {
            let mut row = record(Some(f64::MAX), true);
            row.session_id = Some("sess-big".to_string());
            row.cwd = Some("/work/same".to_string());
            row.timestamp = DateTime::from_timestamp(seconds, 0);
            breakdowns.add_record(&row);
        }
        let (sessions, projects) = breakdowns.into_rows();
        assert_eq!(sessions.len(), 1);
        assert_eq!(projects.len(), 1);
        for totals in sessions
            .iter()
            .map(|session| &session.totals)
            .chain(projects.iter().map(|project| &project.totals))
        {
            assert_eq!(totals.requests, 2);
            assert_eq!(totals.unpriced_requests, totals.requests);
            assert!(totals.cost_usd.is_finite());
        }
    }

    #[test]
    fn merging_sessions_whose_costs_overflow_marks_the_project() {
        let mut breakdowns = ClaudeBreakdowns::default();
        for (session_id, seconds) in [("sess-a", 1), ("sess-b", 2)] {
            let mut row = record(Some(f64::MAX), true);
            row.session_id = Some(session_id.to_string());
            row.cwd = Some("/work/same".to_string());
            row.timestamp = DateTime::from_timestamp(seconds, 0);
            breakdowns.add_record(&row);
        }
        let (sessions, projects) = breakdowns.into_rows();
        // Each session's own sum stays finite.
        for session in &sessions {
            assert!(session.totals.cost_usd.is_finite());
            assert_eq!(session.totals.unpriced_requests, 0);
        }
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].totals.requests, 2);
        assert_eq!(projects[0].totals.unpriced_requests, 2);
        assert!(projects[0].totals.cost_usd.is_finite());
    }

    #[test]
    fn many_sessions_fold_into_one_project_per_cwd() {
        let mut breakdowns = ClaudeBreakdowns::default();
        for index in 0..300_i64 {
            let mut row = record(Some(1.0), true);
            row.session_id = Some(format!("session-{index}"));
            // Every seventh session has no cwd, so it lands in the unnamed project.
            row.cwd = (index % 7 != 0).then(|| format!("/work/project-{}", index % 7));
            row.timestamp = DateTime::from_timestamp(1_750_000_000 + index, 0);
            breakdowns.add_record(&row);
        }
        let (sessions, projects) = breakdowns.into_rows();
        assert_eq!(sessions.len(), 300);
        assert_eq!(projects.len(), 7);
        assert_eq!(projects.iter().map(|p| p.totals.requests).sum::<u32>(), 300);
        assert_eq!(
            projects.iter().map(|p| p.totals.cost_usd).sum::<f64>(),
            300.0
        );
        let unnamed = projects
            .iter()
            .find(|p| p.path.is_none())
            .expect("unnamed project");
        assert_eq!(unnamed.totals.requests, 43);
        for residue in 1..7 {
            let path = format!("/work/project-{residue}");
            let project = projects
                .iter()
                .find(|p| p.path.as_deref() == Some(path.as_str()))
                .expect("project row");
            let expected = if residue == 6 { 42 } else { 43 };
            assert_eq!(project.totals.requests, expected);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_project_identity_ignores_unicode_case() {
        assert_eq!(
            project_key(Some(r"C:\work\Äpp")),
            project_key(Some(r"C:\work\äpp"))
        );
        // Final and medial sigma name the same folder on Windows.
        let sigma = project_key(Some(r"C:\work\ΟΣ"));
        assert_eq!(sigma, project_key(Some(r"C:\work\οσ")));
        assert_eq!(sigma, project_key(Some(r"C:\work\ος")));
    }

    #[cfg(windows)]
    #[test]
    fn slash_forms_of_one_windows_path_share_a_project_row() {
        let mut breakdowns = ClaudeBreakdowns::default();
        for (session_id, cwd, seconds) in [
            ("session-a", "C:/work/alpha", 1_750_000_001),
            ("session-b", r"C:\work\alpha", 1_750_000_000),
        ] {
            let mut row = record(Some(0.5), true);
            row.session_id = Some(session_id.to_string());
            row.cwd = Some(cwd.to_string());
            row.timestamp = DateTime::from_timestamp(seconds, 0);
            breakdowns.add_record(&row);
        }
        let (_, projects) = breakdowns.into_rows();
        assert_eq!(projects.len(), 1);
        // The displayed path keeps the winning session's original spelling.
        assert_eq!(projects[0].path.as_deref(), Some("C:/work/alpha"));
        assert_eq!(projects[0].totals.requests, 2);
    }

    #[test]
    fn posix_folder_names_keep_literal_backslashes() {
        assert_eq!(folder_name("/work/weird\\name", &['/']), "weird\\name");
        assert_eq!(folder_name("/work/alpha/", &['/']), "alpha");
        assert_eq!(folder_name(r"C:\work\alpha\", &['/', '\\']), "alpha");
        assert_eq!(folder_name("C:/work/alpha", &['/', '\\']), "alpha");
    }

    #[test]
    fn posix_trailing_backslash_stays_part_of_the_path() {
        assert_eq!(
            normalize_project_path_with("/work/alpha\\", &['/']),
            "/work/alpha\\"
        );
        assert_eq!(
            normalize_project_path_with("/work/alpha/", &['/']),
            "/work/alpha"
        );
        assert_eq!(
            normalize_project_path_with(r"C:\work\alpha\", &['/', '\\']),
            r"C:\work\alpha"
        );
        assert_eq!(normalize_project_path_with(r"C:\", &['/', '\\']), r"C:\");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_trailing_backslash_is_a_different_posix_project() {
        let mut breakdowns = ClaudeBreakdowns::default();
        for (session_id, cwd, seconds) in [
            ("session-a", "/work/alpha", 1_750_000_001),
            ("session-b", "/work/alpha\\", 1_750_000_000),
        ] {
            let mut row = record(Some(0.5), true);
            row.session_id = Some(session_id.to_string());
            row.cwd = Some(cwd.to_string());
            row.timestamp = DateTime::from_timestamp(seconds, 0);
            breakdowns.add_record(&row);
        }
        let (_, projects) = breakdowns.into_rows();
        assert_eq!(projects.len(), 2);
    }

    #[test]
    fn windows_case_key_uses_single_character_uppercase() {
        assert_eq!(windows_case_key("οσ"), windows_case_key("ος"));
        assert_eq!(windows_case_key("straße"), "STRAßE");
    }

    #[cfg(not(windows))]
    #[test]
    fn project_identity_is_case_sensitive_off_windows() {
        assert_ne!(
            project_key(Some("/work/Äpp")),
            project_key(Some("/work/äpp"))
        );
    }
}
