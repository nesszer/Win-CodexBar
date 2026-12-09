//! Per-session and per-project Pi rows (upstream #5025).
//!
//! The rows are built during the same file walk as the Pi total, so every
//! counted row lands in exactly one session and one project. Sessions merge
//! across files that share a session id; a session mirrored into two roots
//! counts once because the entry dedup set is shared.

use std::collections::HashMap;
use std::path::Path;

use chrono::{DateTime, Utc};

use super::PiEntry;

/// Display name for conversations with neither a working directory nor a Pi folder slug.
const UNKNOWN_PROJECT_NAME: &str = "Unknown project";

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
    /// The session header's working directory, trailing separators trimmed. `None` when absent.
    pub project_path: Option<String>,
    /// The `--<encoded cwd>--` folder name, used when the session has no working directory.
    pub project_slug: Option<String>,
    /// Model IDs, highest cost first (ties by name). Empty only when no row was counted.
    pub models: Vec<String>,
    /// Newest counted row timestamp, or the newest file mtime when no row carries one.
    pub last_activity: Option<DateTime<Utc>>,
    pub totals: PiUsageTotals,
}

/// One Pi project: the sessions that share a working directory (or, without one, a folder slug).
#[derive(Debug, Clone, PartialEq)]
pub struct PiProjectBreakdown {
    /// `None` for sessions without a working directory.
    pub path: Option<String>,
    /// The folder slug of a project that has no working directory.
    pub slug: Option<String>,
    pub totals: PiUsageTotals,
}

impl PiProjectBreakdown {
    /// Last path component of the working directory, the slug's inner name, or the Unknown project name.
    pub fn name(&self) -> String {
        match (self.path.as_deref(), self.slug.as_deref()) {
            (Some(path), _) => path
                .trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(path)
                .to_string(),
            (None, Some(slug)) => slug
                .strip_prefix("--")
                .and_then(|inner| inner.strip_suffix("--"))
                .unwrap_or(slug)
                .to_string(),
            (None, None) => UNKNOWN_PROJECT_NAME.to_string(),
        }
    }
}

/// Trims trailing separators from a session header's working directory. A bare
/// drive root such as `C:\` keeps its separator.
pub(super) fn normalize_project_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let without = trimmed.trim_end_matches(['/', '\\']);
    if without.is_empty() || without.ends_with(':') {
        trimmed.to_string()
    } else {
        without.to_string()
    }
}

/// The `--<encoded cwd>--` folder that holds a session file, if it has that shape.
fn slug_for_file(path: &Path) -> Option<String> {
    let folder = path.parent()?.file_name()?.to_str()?;
    (folder.chars().count() > 4 && folder.starts_with("--") && folder.ends_with("--"))
        .then(|| folder.to_string())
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

/// Session rows under construction, with the cost each model contributed.
type SessionAccumulator = (PiSessionBreakdown, HashMap<String, f64>);

/// Accumulates per-session rows across files.
#[derive(Debug, Default)]
pub struct PiBreakdowns {
    sessions: HashMap<String, SessionAccumulator>,
}

impl PiBreakdowns {
    /// Folds one file's counted rows into its session. Files without a
    /// counted row add nothing.
    pub(super) fn record_file(
        &mut self,
        path: &Path,
        meta: &PiFileMeta,
        totals: PiUsageTotals,
        model_costs: &HashMap<String, f64>,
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
        let (session, costs) = self.sessions.entry(session_id.clone()).or_insert_with(|| {
            (
                PiSessionBreakdown {
                    session_id,
                    title: None,
                    project_path: None,
                    project_slug: None,
                    models: Vec::new(),
                    last_activity: None,
                    totals: PiUsageTotals::default(),
                },
                HashMap::new(),
            )
        });
        if let Some(cwd) = &meta.cwd {
            session.project_path = Some(cwd.clone());
        } else if let Some(slug) = slug_for_file(path) {
            session.project_slug = Some(slug);
        }
        if meta.title_recorded || meta.title.is_some() {
            session.title = meta.title.clone();
        }
        session.last_activity = session.last_activity.max(last_activity);
        session.totals.merge(&totals);
        for (model, cost) in model_costs {
            *costs.entry(model.clone()).or_insert(0.0) += cost;
        }
    }

    /// Session rows (newest activity first, then id) and project rows (cost,
    /// then tokens, then name). Both partition the rows that were recorded.
    pub fn into_rows(self) -> (Vec<PiSessionBreakdown>, Vec<PiProjectBreakdown>) {
        let mut sessions: Vec<PiSessionBreakdown> = self
            .sessions
            .into_values()
            .map(|(mut session, costs)| {
                let mut models: Vec<(String, f64)> = costs.into_iter().collect();
                models.sort_by(|lhs, rhs| rhs.1.total_cmp(&lhs.1).then_with(|| lhs.0.cmp(&rhs.0)));
                session.models = models.into_iter().map(|(model, _)| model).collect();
                session
            })
            .collect();
        sessions.sort_by(|lhs, rhs| {
            rhs.last_activity
                .cmp(&lhs.last_activity)
                .then_with(|| rhs.session_id.cmp(&lhs.session_id))
        });

        // Keyed by project identity: the path (case-insensitive on Windows), else the slug.
        let mut projects: Vec<(String, PiProjectBreakdown)> = Vec::new();
        for session in &sessions {
            let key = project_key(session);
            match projects.iter_mut().find(|(existing, _)| *existing == key) {
                Some((_, project)) => project.totals.merge(&session.totals),
                None => projects.push((
                    key,
                    PiProjectBreakdown {
                        path: session.project_path.clone(),
                        slug: match session.project_path {
                            Some(_) => None,
                            None => session.project_slug.clone(),
                        },
                        totals: session.totals.clone(),
                    },
                )),
            }
        }
        let mut projects: Vec<PiProjectBreakdown> =
            projects.into_iter().map(|(_, project)| project).collect();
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

fn project_key(session: &PiSessionBreakdown) -> String {
    match (&session.project_path, &session.project_slug) {
        (Some(path), _) if cfg!(windows) => format!("path:{}", path.to_ascii_lowercase()),
        (Some(path), _) => format!("path:{path}"),
        (None, Some(slug)) => format!("slug:{slug}"),
        (None, None) => String::new(),
    }
}
