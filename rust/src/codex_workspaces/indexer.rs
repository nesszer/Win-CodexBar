//! Scan Codex rollout JSONL + read-only catalog → project usage snapshot.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use rusqlite::{Connection, OpenFlags};

use crate::agent_sessions::CodexRolloutFirstLineParser;
use crate::codex_costs::codex_period_start;
use crate::core::{
    CodexRequestSplits, CostUsageDayRange, CostUsagePricing, JsonlScanner, sha256_hex,
};

use super::freshness::is_reusable;
use super::project_names::apply_saved_project_names;
use super::projectless::apply_projectless_chats;
use super::sidecar::{SidecarError, WorkspaceUsageSidecar};
use super::thread_names::apply_session_names_and_ranking;
use super::tool_activity::{CodexSessionToolActivity, ToolActivityScan};
use super::turn_performance::{CodexTurnPerformanceSummary, TurnSample, scan_session_turns};
use super::types::{
    CodexLocalProjectUsageSnapshot, CostEstimate, DailyPoint, Progress, ProgressPhase,
    ProjectUsage, SessionUsage, SourceStatus, UsageTotals, untitled_session_label,
};
use super::{CHATS_DISPLAY_NAME, CHATS_PROJECT_ID};

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("codex home could not be resolved")]
    HomeUnresolved,
    #[error(transparent)]
    Sidecar(#[from] SidecarError),
    #[error("workspaces index io failed: {0}")]
    Io(#[from] std::io::Error),
}

/// Resolved local Codex sources for one home scope.
#[derive(Debug, Clone)]
pub struct CodexLocalDataScope {
    pub identifier: String,
    pub codex_home: PathBuf,
    pub sessions_root: PathBuf,
    pub archived_sessions_root: PathBuf,
    pub state_database: PathBuf,
}

impl CodexLocalDataScope {
    /// `CODEX_HOME` → `~/.codex`; the SQLite override is only for thread metadata.
    pub fn resolve() -> Option<Self> {
        let home = non_empty_env("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| dirs::home_dir().map(|h| h.join(".codex")))?;
        Some(Self::from_home(home))
    }

    pub fn from_home(codex_home: PathBuf) -> Self {
        let codex_home = normalize_path(&codex_home);
        let path_str = codex_home.to_string_lossy();
        Self {
            identifier: format!("codex-workspaces:{}", scope_fingerprint(&path_str)),
            sessions_root: codex_home.join("sessions"),
            archived_sessions_root: codex_home.join("archived_sessions"),
            state_database: codex_home.join("state_5.sqlite"),
            codex_home,
        }
    }

    pub fn scope_signature(&self) -> &str {
        &self.identifier
    }
}

/// Public workspaces index API.
#[derive(Debug, Clone)]
pub struct CodexWorkspacesIndex {
    history_days: u32,
    codex_home_override: Option<PathBuf>,
    sidecar_path_override: Option<PathBuf>,
}

impl Default for CodexWorkspacesIndex {
    fn default() -> Self {
        Self::new(30)
    }
}

impl CodexWorkspacesIndex {
    pub fn new(history_days: u32) -> Self {
        Self {
            history_days: history_days.clamp(1, 365),
            codex_home_override: None,
            sidecar_path_override: None,
        }
    }

    pub fn with_codex_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.codex_home_override = Some(home.into());
        self
    }

    pub fn with_sidecar_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.sidecar_path_override = Some(path.into());
        self
    }

    pub fn history_days(&self) -> u32 {
        self.history_days
    }

    pub(super) fn scope(&self) -> Result<CodexLocalDataScope, IndexError> {
        if let Some(home) = &self.codex_home_override {
            return Ok(CodexLocalDataScope::from_home(home.clone()));
        }
        CodexLocalDataScope::resolve().ok_or(IndexError::HomeUnresolved)
    }

    fn sidecar(&self) -> Result<WorkspaceUsageSidecar, IndexError> {
        let path = if let Some(path) = &self.sidecar_path_override {
            path.clone()
        } else {
            WorkspaceUsageSidecar::default_path().ok_or(SidecarError::PathUnavailable)?
        };
        Ok(WorkspaceUsageSidecar::new(path))
    }

    #[cfg(test)]
    pub fn load_cached_snapshot(
        &self,
    ) -> Result<Option<CodexLocalProjectUsageSnapshot>, IndexError> {
        let scope = self.scope()?;
        let sidecar = self.sidecar()?;
        Ok(sidecar.load_latest_snapshot(scope.scope_signature(), self.history_days)?)
    }

    pub(super) fn load_snapshot_at<F>(
        &self,
        force_refresh: bool,
        mut progress: F,
        now: DateTime<Utc>,
    ) -> Result<CodexLocalProjectUsageSnapshot, IndexError>
    where
        F: FnMut(Progress),
    {
        let scope = self.scope()?;
        let sidecar = self.sidecar()?;
        let source_status = read_catalog_status(&scope.state_database);
        let zone = crate::cost_reporting_period::cost_bucket_zone();
        let today = zone.date(now);

        if !force_refresh {
            match sidecar.load_latest_snapshot(scope.scope_signature(), self.history_days) {
                Ok(Some(mut cached)) if is_reusable(cached.updated_at, now, &zone) => {
                    cached.source_status = source_status;
                    let sqlite_env = non_empty_env("CODEX_SQLITE_HOME");
                    apply_session_names_and_ranking(
                        &mut cached,
                        &scope.codex_home,
                        sqlite_env.as_deref(),
                    );
                    apply_saved_project_names(
                        &mut cached,
                        &scope.codex_home,
                        sqlite_env.as_deref(),
                    );
                    apply_projectless_chats(&mut cached, &scope.codex_home, sqlite_env.as_deref());
                    return Ok(cached);
                }
                Ok(_) => {}
                Err(error) => return Err(error.into()),
            }
        }

        progress(Progress::phase(ProgressPhase::ScanningLogs));
        let range = self.history_range(today);
        let files = list_rollout_files(&scope, &range);

        #[allow(
            clippy::cast_possible_truncation,
            reason = "progress UI field is u32; a session file count above 4 billion is not realistic"
        )]
        let total_file_count = files.len() as u32;
        progress(Progress {
            phase: ProgressPhase::ScanningLogs,
            processed_file_count: Some(0),
            total_file_count: Some(total_file_count),
            indexed_file_count: 0,
            skipped_file_count: 0,
        });

        progress(Progress::phase(ProgressPhase::IndexingProjects));
        let mut session_buckets: HashMap<String, SessionBucket> = HashMap::new();
        // Completed turns keyed by turn id per session, so a turn copied into
        // two rollout files counts once.
        let mut session_turns: HashMap<String, BTreeMap<String, TurnSample>> = HashMap::new();
        let mut daily_acc: HashMap<String, DailyAcc> = HashMap::new();
        let mut indexed = 0u32;
        let mut skipped = 0u32;

        for (idx, path) in files.iter().enumerate() {
            match index_one_file(path, &range) {
                Some(parsed) => {
                    merge_daily(&mut daily_acc, &parsed.day_models, &parsed.day_splits);
                    let turns = scan_session_turns(path, &parsed.session_id, &range);
                    session_turns
                        .entry(parsed.session_id.clone())
                        .or_default()
                        .extend(turns.into_iter().map(|turn| (turn.turn_id.clone(), turn)));
                    let entry = session_buckets
                        .entry(parsed.session_id.clone())
                        .or_insert_with(|| SessionBucket::new(&parsed));
                    entry.merge(parsed);
                    indexed = indexed.saturating_add(1);
                }
                None => {
                    skipped = skipped.saturating_add(1);
                }
            }
            if idx == 0 || (idx + 1) % 25 == 0 || idx + 1 == files.len() {
                #[allow(
                    clippy::cast_possible_truncation,
                    reason = "index within the same files list whose len fits u32"
                )]
                let processed = (idx + 1) as u32;
                progress(Progress {
                    phase: ProgressPhase::IndexingProjects,
                    processed_file_count: Some(processed),
                    total_file_count: Some(total_file_count),
                    indexed_file_count: indexed,
                    skipped_file_count: skipped,
                });
            }
        }

        // Archived rollouts that exist only as `.jsonl.zst` are not part of
        // the index totals, but their turns belong to sessions that are.
        for path in list_zst_only_rollout_files(&scope, &range, &files) {
            let Ok(Some(session_id)) = JsonlScanner::read_codex_request_thread_id(&path) else {
                continue;
            };
            if !session_buckets.contains_key(&session_id) {
                continue;
            }
            let turns = scan_session_turns(&path, &session_id, &range);
            session_turns
                .entry(session_id)
                .or_default()
                .extend(turns.into_iter().map(|turn| (turn.turn_id.clone(), turn)));
        }

        for (session_id, turns) in session_turns {
            if let Some(bucket) = session_buckets.get_mut(&session_id) {
                let samples = turns.into_values().collect::<Vec<_>>();
                bucket.turn_performance = CodexTurnPerformanceSummary::from_samples(&samples);
            }
        }

        let mut projects = build_projects(&session_buckets);
        sort_projects(&mut projects);

        let mut total = UsageTotals::default();
        for p in &projects {
            total.add_assign(&p.totals);
        }

        let mut daily: Vec<DailyPoint> = daily_acc
            .into_iter()
            .map(|(day, acc)| DailyPoint {
                day,
                total_tokens: acc.total_tokens,
                cached_input_tokens: acc.cached_input_tokens,
                estimated_cost_usd: if acc.unknown_tokens == 0 || acc.known_usd > 0.0 {
                    Some(acc.known_usd)
                } else {
                    None
                },
            })
            .collect();
        daily.sort_by(|a, b| a.day.cmp(&b.day));

        let sessions: Vec<SessionUsage> = session_buckets
            .values()
            .map(SessionBucket::to_session_usage)
            .collect();

        let mut snapshot = CodexLocalProjectUsageSnapshot {
            // Scan-start time, so a snapshot that began before midnight counts as yesterday's.
            updated_at: now,
            history_days: self.history_days,
            scope_signature: scope.scope_signature().to_string(),
            indexed_file_count: indexed,
            skipped_file_count: skipped,
            total,
            sessions,
            projects,
            daily,
            source_status,
        };
        let sqlite_env = non_empty_env("CODEX_SQLITE_HOME");
        apply_session_names_and_ranking(&mut snapshot, &scope.codex_home, sqlite_env.as_deref());
        apply_saved_project_names(&mut snapshot, &scope.codex_home, sqlite_env.as_deref());
        apply_projectless_chats(&mut snapshot, &scope.codex_home, sqlite_env.as_deref());

        progress(Progress::phase(ProgressPhase::Saving));
        sidecar.publish_snapshot(&snapshot)?;
        Ok(snapshot)
    }

    pub(super) fn history_range(&self, today: NaiveDate) -> CostUsageDayRange {
        CostUsageDayRange::new(codex_period_start(today, self.history_days), today)
    }

    /// Native tool operations of one conversation, read on demand from the
    /// same rollout files the usage index covers. Never touches the sidecar.
    pub fn load_session_tool_activity(
        &self,
        session_id: &str,
    ) -> Result<CodexSessionToolActivity, IndexError> {
        self.load_session_tool_activity_at(session_id, Utc::now())
    }

    pub(super) fn load_session_tool_activity_at(
        &self,
        session_id: &str,
        now: DateTime<Utc>,
    ) -> Result<CodexSessionToolActivity, IndexError> {
        let scope = self.scope()?;
        let zone = crate::cost_reporting_period::cost_bucket_zone();
        let range = self.history_range(zone.date(now));
        let files = list_rollout_files(&scope, &range);
        // Rollout names carry the session id; the first-line identity decides.
        let mut owned: Vec<&PathBuf> = files
            .iter()
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().contains(session_id))
            })
            .filter(|path| rollout_session_id(path).is_some_and(|(id, _)| id == session_id))
            .collect();
        if owned.is_empty() {
            owned = files
                .iter()
                .filter(|path| rollout_session_id(path).is_some_and(|(id, _)| id == session_id))
                .collect();
        }
        let zst_only = list_zst_only_rollout_files(&scope, &range, &files);
        let mut scan = ToolActivityScan::new(session_id);
        for path in owned {
            scan.scan_file(path);
        }
        for path in &zst_only {
            let matches = match JsonlScanner::read_codex_request_thread_id(path) {
                Ok(id) => id.is_some_and(|id| id == session_id),
                // An archive that cannot be read is this session's when its
                // name says so. Scanning it marks the result partial.
                Err(_) => path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().contains(session_id)),
            };
            if matches {
                scan.scan_file(path);
            }
        }
        Ok(scan.finish(|completed_at| {
            let key = CostUsageDayRange::day_key(zone.date(*completed_at));
            CostUsageDayRange::is_in_range(&key, &range.since_key, &range.until_key)
        }))
    }
}

/// Every rollout in the history window, from dated and flat folders alike.
pub(super) fn list_rollout_files(
    scope: &CodexLocalDataScope,
    range: &CostUsageDayRange,
) -> Vec<PathBuf> {
    let mut files = list_session_files(&scope.sessions_root, range);
    files.extend(list_session_files(&scope.archived_sessions_root, range));
    // Codex archives a thread by moving its rollout into the flat
    // `archived_sessions` folder, and older builds kept rollouts flat in
    // the sessions root (upstream `listCodexSessionFilesFlat`). A flat
    // file named like one already listed is a copy of that session, so
    // it is skipped and the session is counted once.
    let mut names: HashSet<_> = files
        .iter()
        .filter_map(|path| path.file_name().map(ToOwned::to_owned))
        .collect();
    for path in list_flat_session_files(&scope.sessions_root, range)
        .into_iter()
        .chain(list_flat_session_files(
            &scope.archived_sessions_root,
            range,
        ))
    {
        if path
            .file_name()
            .is_some_and(|name| names.insert(name.to_owned()))
        {
            files.push(path);
        }
    }
    files.sort();
    files.dedup();
    files
}

/// Rollouts present only as their `.jsonl.zst` archive, as the `.jsonl` paths
/// they replace, from dated and flat folders under both roots. A file name
/// already listed by `list_rollout_files` is skipped so a session counts once.
pub(super) fn list_zst_only_rollout_files(
    scope: &CodexLocalDataScope,
    range: &CostUsageDayRange,
    listed: &[PathBuf],
) -> Vec<PathBuf> {
    let mut names: HashSet<_> = listed
        .iter()
        .filter_map(|path| path.file_name().map(ToOwned::to_owned))
        .collect();
    let mut files = Vec::new();
    for root in [&scope.sessions_root, &scope.archived_sessions_root] {
        let dated = JsonlScanner::list_codex_session_files(
            root,
            &range.scan_since_key,
            &range.scan_until_key,
        );
        let flat = JsonlScanner::list_codex_flat_session_files(
            root,
            &range.scan_since_key,
            &range.scan_until_key,
        )
        .unwrap_or_default();
        for path in dated.into_iter().chain(flat) {
            if path.is_file() {
                continue;
            }
            if path
                .file_name()
                .is_some_and(|name| names.insert(name.to_owned()))
            {
                files.push(path);
            }
        }
    }
    files.sort();
    files.dedup();
    files
}

/// `(session id, cwd)` from the rollout's first line, else the file name.
pub(super) fn rollout_session_id(path: &Path) -> Option<(String, Option<String>)> {
    let first_line = CodexRolloutFirstLineParser::read_first_line(path)?;
    if let Some(meta) = CodexRolloutFirstLineParser::parse(&first_line) {
        return Some((meta.session_id, meta.cwd));
    }
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let id = stem
        .rsplit('-')
        .next()
        .filter(|s| s.len() >= 8)
        .map(|s| s.to_string())
        .unwrap_or(stem);
    Some((id, None))
}

#[derive(Debug, Clone)]
struct ParsedFile {
    session_id: String,
    cwd: Option<String>,
    title: Option<String>,
    project_id: String,
    project_display_name: String,
    project_path: Option<String>,
    totals: UsageTotals,
    cost: CostEstimate,
    model_tokens: HashMap<String, u64>,
    day_models: HashMap<String, HashMap<String, (u64, u64, u64)>>,
    /// Request-level long-context splits of `day_models`, one per day/model.
    day_splits: CodexRequestSplits,
    started_at: Option<DateTime<Utc>>,
    latest_activity: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
struct SessionBucket {
    id: String,
    project_id: String,
    project_display_name: String,
    project_path: Option<String>,
    cwd: Option<String>,
    title: Option<String>,
    totals: UsageTotals,
    cost: CostEstimate,
    model_tokens: HashMap<String, u64>,
    started_at: Option<DateTime<Utc>>,
    latest_activity: Option<DateTime<Utc>>,
    turn_performance: Option<CodexTurnPerformanceSummary>,
}

impl SessionBucket {
    fn new(parsed: &ParsedFile) -> Self {
        Self {
            id: parsed.session_id.clone(),
            project_id: parsed.project_id.clone(),
            project_display_name: parsed.project_display_name.clone(),
            project_path: parsed.project_path.clone(),
            cwd: parsed.cwd.clone(),
            title: parsed.title.clone(),
            totals: UsageTotals::default(),
            cost: CostEstimate::default(),
            model_tokens: HashMap::new(),
            started_at: None,
            latest_activity: None,
            turn_performance: None,
        }
    }

    fn merge(&mut self, parsed: ParsedFile) {
        self.totals.add_assign(&parsed.totals);
        self.cost.add_assign(&parsed.cost);
        if self.cwd.is_none() {
            self.cwd = parsed.cwd;
        }
        if self.title.is_none() {
            self.title = parsed.title;
        }
        if self.project_path.is_none() {
            self.project_path = parsed.project_path;
            self.project_display_name = parsed.project_display_name;
            self.project_id = parsed.project_id;
        }
        self.started_at = self.started_at.into_iter().chain(parsed.started_at).min();
        self.latest_activity = self
            .latest_activity
            .into_iter()
            .chain(parsed.latest_activity)
            .max();
        for (model, tokens) in parsed.model_tokens {
            *self.model_tokens.entry(model).or_default() = self
                .model_tokens
                .get(&model)
                .copied()
                .unwrap_or(0)
                .saturating_add(tokens);
        }
    }

    fn top_model(&self) -> Option<String> {
        self.model_tokens
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
            .map(|(m, _)| m.clone())
    }

    fn to_session_usage(&self) -> SessionUsage {
        SessionUsage {
            id: self.id.clone(),
            project_id: self.project_id.clone(),
            display_title: self
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| untitled_session_label(&self.id)),
            cwd: self.cwd.clone(),
            started_at: self.started_at,
            latest_activity: self.latest_activity,
            totals: self.totals,
            cost_estimate: self.cost,
            top_model: self.top_model(),
            turn_performance: self.turn_performance.clone(),
        }
    }
}

#[derive(Default)]
struct DailyAcc {
    total_tokens: u64,
    cached_input_tokens: u64,
    known_usd: f64,
    unknown_tokens: u64,
}

/// Project order: latest activity first, then display name, then id.
/// The id tie-break keeps same-named projects (and their privacy numbers) in
/// one order across scans; projects are built from a `HashMap`.
pub(super) fn sort_projects(projects: &mut [ProjectUsage]) {
    projects.sort_by(|a, b| {
        b.latest_activity
            .cmp(&a.latest_activity)
            .then_with(|| a.display_name.cmp(&b.display_name))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn build_projects(sessions: &HashMap<String, SessionBucket>) -> Vec<ProjectUsage> {
    let mut by_project: HashMap<String, Vec<&SessionBucket>> = HashMap::new();
    for session in sessions.values() {
        by_project
            .entry(session.project_id.clone())
            .or_default()
            .push(session);
    }

    by_project
        .into_values()
        .map(|mut buckets| {
            buckets.sort_by(|a, b| {
                b.latest_activity
                    .cmp(&a.latest_activity)
                    .then_with(|| a.id.cmp(&b.id))
            });
            let first = buckets[0];
            let mut totals = UsageTotals::default();
            let mut cost = CostEstimate::default();
            let mut model_tokens: HashMap<String, u64> = HashMap::new();
            let mut latest = None;
            for b in &buckets {
                totals.add_assign(&b.totals);
                cost.add_assign(&b.cost);
                latest = latest.into_iter().chain(b.latest_activity).max();
                for (model, tokens) in &b.model_tokens {
                    *model_tokens.entry(model.clone()).or_default() += *tokens;
                }
            }
            let top_model = model_tokens
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)))
                .map(|(m, _)| m);
            ProjectUsage {
                id: first.project_id.clone(),
                display_name: first.project_display_name.clone(),
                path: first.project_path.clone(),
                totals,
                cost_estimate: cost,
                #[allow(clippy::cast_possible_truncation, reason = "session count per project fits u32; capped upstream by the files-list length")]
                session_count: buckets.len() as u32,
                latest_activity: latest,
                top_model,
                top_sessions: Vec::new(),
                is_projectless: false,
            }
        })
        .collect()
}

fn index_one_file(path: &Path, range: &CostUsageDayRange) -> Option<ParsedFile> {
    let (session_id, cwd) = rollout_session_id(path)?;

    let parsed = JsonlScanner::parse_codex_file(path, range, 0, None, None).ok()?;
    if parsed.records.is_empty() && parsed.last_model.is_none() {
        // Still index empty sessions with metadata when they fall in range by mtime/name.
        // Skip only when there is truly nothing usable.
        if cwd.is_none() && meta_day_out_of_range(path, range) {
            return None;
        }
    }

    let identity = project_identity(cwd.as_deref());
    let mut totals = UsageTotals::default();
    let mut cost = CostEstimate::default();
    let mut model_tokens: HashMap<String, u64> = HashMap::new();
    let mut day_models: HashMap<String, HashMap<String, (u64, u64, u64)>> = HashMap::new();
    let mut day_splits: CodexRequestSplits = HashMap::new();

    for (record, _) in &parsed.records {
        let input = record.input.max(0) as u64;
        let cached = (record.cached.max(0) as u64).min(input);
        let output = record.output.max(0) as u64;
        let part = UsageTotals::from_parts(input, cached, output);
        totals.add_assign(&part);

        let model = CostUsagePricing::normalize_codex_model(&record.model);
        let tokens = input.saturating_add(output);
        *model_tokens.entry(model.clone()).or_default() += tokens;
        let day_entry = day_models
            .entry(record.day_key.clone())
            .or_default()
            .entry(model.clone())
            .or_default();
        day_entry.0 = day_entry.0.saturating_add(input);
        day_entry.1 = day_entry.1.saturating_add(cached);
        day_entry.2 = day_entry.2.saturating_add(output);

        if CostUsagePricing::codex_request_split_applies(&model) {
            let split = day_splits
                .entry(record.day_key.clone())
                .or_default()
                .entry(model.clone())
                .or_default();
            let target = if CostUsagePricing::codex_request_is_long_context(input) {
                &mut split.long
            } else {
                &mut split.short
            };
            let values =
                [input, cached, output].map(|value| i64::try_from(value).unwrap_or(i64::MAX));
            for (slot, value) in target.iter_mut().zip(values) {
                *slot = slot.saturating_add(value);
            }
        }

        match codex_cost_on_day(&record.day_key, &model, input, cached, output) {
            Some(usd) => cost.known_usd += usd,
            None => cost.unknown_tokens = cost.unknown_tokens.saturating_add(tokens),
        }
    }

    if model_tokens.is_empty()
        && let Some(model) = parsed
            .last_model
            .as_deref()
            .map(CostUsagePricing::normalize_codex_model)
    {
        model_tokens.insert(model, 0);
    }

    let token_times = [
        parsed.first_token_timestamp.as_deref(),
        parsed.last_token_timestamp.as_deref(),
    ];
    let (started_at, latest_activity) = file_activity_bounds(path, &day_models, token_times);

    Some(ParsedFile {
        session_id,
        cwd,
        title: None,
        project_id: identity.0,
        project_display_name: identity.1,
        project_path: identity.2,
        totals,
        cost,
        model_tokens,
        day_models,
        day_splits,
        started_at,
        latest_activity,
    })
}

fn merge_daily(
    daily: &mut HashMap<String, DailyAcc>,
    day_models: &HashMap<String, HashMap<String, (u64, u64, u64)>>,
    day_splits: &CodexRequestSplits,
) {
    for (day, models) in day_models {
        let acc = daily.entry(day.clone()).or_default();
        for (model, (input, cached, output)) in models {
            let tokens = input.saturating_add(*output);
            acc.total_tokens = acc.total_tokens.saturating_add(tokens);
            acc.cached_input_tokens = acc.cached_input_tokens.saturating_add(*cached);
            let packed =
                [*input, *cached, *output].map(|value| i64::try_from(value).unwrap_or(i64::MAX));
            let split = day_splits
                .get(day)
                .and_then(|models| models.get(model))
                .filter(|split| split.matches_packed(&packed));
            let usd = match split {
                Some(split) => CostUsagePricing::codex_split_cost_usd(
                    model,
                    split.short_unsigned(),
                    split.long_unsigned(),
                    CostUsageDayRange::parse_day_key(day),
                ),
                None => codex_cost_on_day(day, model, *input, *cached, *output),
            };
            match usd {
                Some(usd) => acc.known_usd += usd,
                None => acc.unknown_tokens = acc.unknown_tokens.saturating_add(tokens),
            }
        }
    }
}

/// Prices at the usage day's rates, like the cost scanners, so usage from
/// before a model's repricing keeps the rates it was billed at.
pub(super) fn codex_cost_on_day(
    day: &str,
    model: &str,
    input: u64,
    cached: u64,
    output: u64,
) -> Option<f64> {
    match CostUsageDayRange::parse_day_key(day) {
        Some(day) => CostUsagePricing::codex_cost_usd_at_date(model, input, cached, output, day),
        None => CostUsagePricing::codex_cost_usd(model, input, cached, output),
    }
}

fn list_session_files(root: &Path, range: &CostUsageDayRange) -> Vec<PathBuf> {
    if !root.exists() {
        return Vec::new();
    }
    JsonlScanner::list_codex_session_files(root, &range.scan_since_key, &range.scan_until_key)
        .into_iter()
        // A `.jsonl.zst`-only rollout lists under its absent plain path; the
        // indexer reads plain files only, so it stays out of the listing.
        .filter(|path| path.is_file())
        .collect()
}

/// Rollouts kept directly in `root`; a missing folder lists nothing.
fn list_flat_session_files(root: &Path, range: &CostUsageDayRange) -> Vec<PathBuf> {
    JsonlScanner::list_codex_flat_session_files(root, &range.scan_since_key, &range.scan_until_key)
        .unwrap_or_default()
        // A `.jsonl.zst`-only rollout lists under its absent plain path; the
        // indexer reads plain files only, so it stays out of the listing.
        .into_iter()
        .filter(|path| path.is_file())
        .collect()
}

fn read_catalog_status(db_path: &Path) -> SourceStatus {
    if !db_path.exists() {
        return SourceStatus::CatalogMissing;
    }
    let open = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    );
    let conn = match open {
        Ok(c) => c,
        Err(e) => {
            let msg = e.to_string().to_ascii_lowercase();
            return if msg.contains("locked") || msg.contains("busy") {
                SourceStatus::CatalogLocked
            } else if msg.contains("not a database") || msg.contains("corrupt") {
                SourceStatus::CatalogCorrupt
            } else {
                SourceStatus::CatalogIncompatible
            };
        }
    };
    // Best-effort tuning of a read-only probe connection: a rejected
    // busy_timeout or pragma still leaves the queries below to surface
    // locked/corrupt states.
    let _busy = conn.busy_timeout(std::time::Duration::from_millis(250));
    let _pragma = conn.execute_batch("PRAGMA query_only = ON;");

    let has_threads: Result<bool, _> = conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'threads' LIMIT 1",
        [],
        |_| Ok(true),
    );
    match has_threads {
        Ok(true) => {}
        Ok(false) => return SourceStatus::CatalogIncompatible,
        Err(e) => {
            let msg = e.to_string().to_ascii_lowercase();
            return if msg.contains("locked") || msg.contains("busy") {
                SourceStatus::CatalogLocked
            } else if msg.contains("corrupt") || msg.contains("not a database") {
                SourceStatus::CatalogCorrupt
            } else {
                SourceStatus::CatalogIncompatible
            };
        }
    }

    // Probe a cheap read so locked/corrupt states surface.
    match conn.query_row("SELECT COUNT(*) FROM threads", [], |r| r.get::<_, i64>(0)) {
        Ok(_) => SourceStatus::Complete,
        Err(e) => {
            let msg = e.to_string().to_ascii_lowercase();
            if msg.contains("locked") || msg.contains("busy") {
                SourceStatus::CatalogLocked
            } else if msg.contains("corrupt") {
                SourceStatus::CatalogCorrupt
            } else {
                SourceStatus::CatalogIncompatible
            }
        }
    }
}

/// Project identity from cwd: `(id, display_name, path)`.
pub fn project_identity(cwd: Option<&str>) -> (String, String, Option<String>) {
    let Some(cwd) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return (
            CHATS_PROJECT_ID.to_string(),
            CHATS_DISPLAY_NAME.to_string(),
            None,
        );
    };
    let root = resolve_project_root(Path::new(cwd));
    let path = normalize_path(&root);
    let path_str = path.to_string_lossy().replace('\\', "/");
    let id = format!("project-{}", &sha256_hex(path_str.as_bytes())[..16]);
    let display = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path_str.clone());
    (id, display, Some(path_str))
}

fn resolve_project_root(cwd: &Path) -> PathBuf {
    if !cwd.exists() {
        return cwd.to_path_buf();
    }
    let mut current = if cwd.is_file() {
        cwd.parent().unwrap_or(cwd).to_path_buf()
    } else {
        cwd.to_path_buf()
    };
    loop {
        if current.join(".git").exists() {
            return current;
        }
        match current.parent() {
            Some(parent) if parent != current => current = parent.to_path_buf(),
            _ => return cwd.to_path_buf(),
        }
    }
}

fn scope_fingerprint(value: &str) -> String {
    // FNV-1a 64-bit, matching upstream CodexLocalDataScope.
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    format!("{hash:x}")
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key).ok().and_then(|v| {
        let t = v.trim();
        if t.is_empty() {
            None
        } else {
            Some(t.to_string())
        }
    })
}

fn normalize_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Token-event timestamps give the real activity window. Without them the
/// window falls back to the usage day keys, with the end capped at the file's
/// mtime so a day key never reports activity later than the file was written.
fn file_activity_bounds(
    path: &Path,
    day_models: &HashMap<String, HashMap<String, (u64, u64, u64)>>,
    token_times: [Option<&str>; 2],
) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    let stamps: Vec<DateTime<Utc>> = token_times
        .into_iter()
        .flatten()
        .filter_map(|s| DateTime::parse_from_rfc3339(s.trim()).ok())
        .map(|d| d.with_timezone(&Utc))
        .collect();
    if let (Some(first), Some(last)) = (stamps.iter().min(), stamps.iter().max()) {
        return (Some(*first), Some(*last));
    }

    let mut earliest: Option<NaiveDate> = None;
    let mut latest: Option<NaiveDate> = None;
    for day in day_models.keys() {
        if let Ok(d) = NaiveDate::parse_from_str(day, "%Y-%m-%d") {
            earliest = Some(earliest.map_or(d, |e| e.min(d)));
            latest = Some(latest.map_or(d, |e| e.max(d)));
        }
    }
    let started = earliest
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|n| Utc.from_utc_datetime(&n));
    let mut end = latest
        .and_then(|d| d.and_hms_opt(23, 59, 59))
        .map(|n| Utc.from_utc_datetime(&n));
    if let Ok(meta) = fs::metadata(path)
        && let Ok(modified) = meta.modified()
    {
        let modified = DateTime::<Utc>::from(modified);
        end = Some(end.map_or(modified, |e| e.min(modified)));
    }
    let started = match (started, end) {
        (Some(s), Some(e)) => Some(s.min(e)),
        (s, e) => s.or(e),
    };
    (started, end)
}

fn meta_day_out_of_range(path: &Path, range: &CostUsageDayRange) -> bool {
    // Best-effort: parent folder name YYYY/MM/DD or mtime.
    if let Some(day) = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|d| d.to_str())
        .filter(|d| d.len() == 2)
    {
        // day folder — reconstruct from parents
        let parts: Vec<_> = path
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect();
        if parts.len() >= 3 {
            let y = parts[parts.len() - 3];
            let m = parts[parts.len() - 2];
            let d = day;
            if let Ok(date) = NaiveDate::parse_from_str(&format!("{y}-{m}-{d}"), "%Y-%m-%d") {
                let key = CostUsageDayRange::day_key(date);
                return !CostUsageDayRange::is_in_range(&key, &range.since_key, &range.until_key);
            }
        }
    }
    false
}

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
