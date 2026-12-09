//! Per-session and per-project Pi rows (upstream #5025).
//!
//! The rows are built during the same file walk as the Pi total, so every
//! counted row lands in exactly one session and one project. Sessions merge
//! across files that share a session id; a session mirrored into two roots
//! counts once because the entry dedup set is shared.

use std::collections::HashMap;

use chrono::{DateTime, Utc};

use super::PiEntry;

/// Display name for conversations whose session header has no working directory.
pub const UNKNOWN_PROJECT_NAME: &str = "Unknown project";

/// Token and cost totals for one group of Pi rows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PiUsageTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: f64,
    pub requests: u32,
    /// Requests whose price was unknown. Their cost adds nothing to `cost_usd`.
    pub unpriced_requests: u32,
}

impl PiUsageTotals {
    /// Pi reports cache reads and writes outside `input`, so the total adds
    /// them (the same rule as the daily and window totals).
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub(super) fn add_entry(&mut self, entry: &PiEntry) {
        self.input_tokens = self.input_tokens.saturating_add(entry.input);
        self.output_tokens = self.output_tokens.saturating_add(entry.output);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(entry.cache_read);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(entry.cache_create);
        self.cost_usd += entry.cost;
        self.requests = self.requests.saturating_add(1);
        if !entry.pricing_known {
            self.unpriced_requests = self.unpriced_requests.saturating_add(1);
        }
    }

    fn merge(&mut self, other: &PiUsageTotals) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.cost_usd += other.cost_usd;
        self.requests = self.requests.saturating_add(other.requests);
        self.unpriced_requests = self
            .unpriced_requests
            .saturating_add(other.unpriced_requests);
    }
}

/// One Pi conversation (session id).
#[derive(Debug, Clone, PartialEq)]
pub struct PiSessionBreakdown {
    pub session_id: String,
    pub title: Option<String>,
    /// The session header's working directory, trimmed. `None` is the Unknown project.
    pub project_path: Option<String>,
    /// Newest counted row timestamp.
    pub last_activity: Option<DateTime<Utc>>,
    pub totals: PiUsageTotals,
}

/// One Pi project: the sessions that share a working directory.
#[derive(Debug, Clone, PartialEq)]
pub struct PiProjectBreakdown {
    /// `None` for sessions without a working directory.
    pub path: Option<String>,
    pub totals: PiUsageTotals,
}

impl PiProjectBreakdown {
    /// Last path component of the working directory, or the Unknown project name.
    pub fn name(&self) -> String {
        match self.path.as_deref() {
            None => UNKNOWN_PROJECT_NAME.to_string(),
            Some(path) => path
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(path)
                .to_string(),
        }
    }
}

/// Facts read from one session file: its header and title records.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct PiFileMeta {
    pub(super) session_id: Option<String>,
    pub(super) cwd: Option<String>,
    pub(super) title: Option<String>,
    /// A title record (`title`, `session_info`) or the header title was seen.
    /// The latest such record wins, and an empty name clears the title.
    pub(super) title_recorded: bool,
}

/// Accumulates per-session rows across files.
#[derive(Debug, Default)]
pub struct PiBreakdowns {
    sessions: HashMap<String, PiSessionBreakdown>,
}

impl PiBreakdowns {
    /// Folds one file's counted rows into its session. Files without a
    /// counted row add nothing.
    pub(super) fn record_file(
        &mut self,
        path: &std::path::Path,
        meta: &PiFileMeta,
        totals: PiUsageTotals,
        last_activity: Option<DateTime<Utc>>,
    ) {
        if totals.requests == 0 {
            return;
        }
        let session_id = meta
            .session_id
            .clone()
            .unwrap_or_else(|| match path.file_stem() {
                Some(stem) => stem.to_string_lossy().into_owned(),
                None => path.display().to_string(),
            });
        let session =
            self.sessions
                .entry(session_id.clone())
                .or_insert_with(|| PiSessionBreakdown {
                    session_id,
                    title: None,
                    project_path: None,
                    last_activity: None,
                    totals: PiUsageTotals::default(),
                });
        if let Some(cwd) = &meta.cwd {
            session.project_path = Some(cwd.clone());
        }
        if meta.title_recorded || meta.title.is_some() {
            session.title = meta.title.clone();
        }
        session.last_activity = session.last_activity.max(last_activity);
        session.totals.merge(&totals);
    }

    /// Session rows (newest activity first, then id) and project rows (cost,
    /// then tokens, then name). Both partition the rows that were recorded.
    pub fn into_rows(self) -> (Vec<PiSessionBreakdown>, Vec<PiProjectBreakdown>) {
        let mut sessions: Vec<PiSessionBreakdown> = self.sessions.into_values().collect();
        sessions.sort_by(|lhs, rhs| {
            rhs.last_activity
                .cmp(&lhs.last_activity)
                .then_with(|| rhs.session_id.cmp(&lhs.session_id))
        });

        let mut projects: Vec<PiProjectBreakdown> = Vec::new();
        for session in &sessions {
            match projects
                .iter_mut()
                .find(|project| project.path == session.project_path)
            {
                Some(project) => project.totals.merge(&session.totals),
                None => projects.push(PiProjectBreakdown {
                    path: session.project_path.clone(),
                    totals: session.totals.clone(),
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
