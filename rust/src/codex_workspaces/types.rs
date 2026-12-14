//! Snapshot DTOs for Codex local Workspaces indexing.

use std::cmp::Ordering;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::turn_performance::CodexTurnPerformanceSummary;

/// Progress phases emitted while building a workspaces snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProgressPhase {
    ScanningLogs,
    IndexingProjects,
    Saving,
}

/// Progress callback payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub phase: ProgressPhase,
    pub processed_file_count: Option<u32>,
    pub total_file_count: Option<u32>,
    pub indexed_file_count: u32,
    pub skipped_file_count: u32,
}

impl Progress {
    pub fn phase(phase: ProgressPhase) -> Self {
        Self {
            phase,
            processed_file_count: None,
            total_file_count: None,
            indexed_file_count: 0,
            skipped_file_count: 0,
        }
    }
}

/// Completeness of the read-only Codex thread catalog (`state_5.sqlite`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub enum SourceStatus {
    Complete,
    CatalogMissing,
    CatalogLocked,
    CatalogCorrupt,
    CatalogIncompatible,
}

impl SourceStatus {
    pub fn is_partial(self) -> bool {
        self != Self::Complete
    }
}

/// Known vs unknown cost split. Unknown pricing never becomes a synthetic zero.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct CostEstimate {
    pub known_usd: f64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub unknown_tokens: u64,
}

impl Default for CostEstimate {
    fn default() -> Self {
        Self {
            known_usd: 0.0,
            unknown_tokens: 0,
        }
    }
}

impl CostEstimate {
    pub fn add_assign(&mut self, other: &Self) {
        self.known_usd += other.known_usd;
        self.unknown_tokens = self.unknown_tokens.saturating_add(other.unknown_tokens);
    }
}

/// Aggregated token totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct UsageTotals {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub input_tokens: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub cached_input_tokens: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub output_tokens: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_tokens: u64,
}

impl UsageTotals {
    pub fn add_assign(&mut self, other: &Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(other.cached_input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens);
    }

    pub fn from_parts(input: u64, cached: u64, output: u64) -> Self {
        let cached = cached.min(input);
        Self {
            input_tokens: input,
            cached_input_tokens: cached,
            output_tokens: output,
            total_tokens: input.saturating_add(output),
        }
    }
}

/// One calendar-day aggregate point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct DailyPoint {
    pub day: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub total_tokens: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub cached_input_tokens: u64,
    pub estimated_cost_usd: Option<f64>,
}

/// Per-session usage row (top sessions only on projects).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct SessionUsage {
    pub id: String,
    pub project_id: String,
    pub display_title: String,
    pub cwd: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    pub started_at: Option<DateTime<Utc>>,
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    pub latest_activity: Option<DateTime<Utc>>,
    pub totals: UsageTotals,
    pub cost_estimate: CostEstimate,
    pub top_model: Option<String>,
    /// Native Codex turn latency and throughput (upstream #4304). `None` when no
    /// completed turn in the window has agreeing timing and token evidence.
    #[serde(default)]
    pub turn_performance: Option<CodexTurnPerformanceSummary>,
}

impl SessionUsage {
    /// Cost used for ranking: `None` when nothing could be priced, so unpriced
    /// sessions sort after priced ones (a priced zero stays priced).
    pub fn ranking_cost_usd(&self) -> Option<f64> {
        let cost = self.cost_estimate;
        (cost.unknown_tokens == 0 || cost.known_usd > 0.0).then_some(cost.known_usd)
    }

    /// Ranking order for the sessions panel: cost descending with unpriced
    /// last, then tokens descending, latest activity descending, id ascending.
    pub fn rank_cmp(&self, other: &Self) -> Ordering {
        match (self.ranking_cost_usd(), other.ranking_cost_usd()) {
            (Some(left), Some(right)) => right.total_cmp(&left),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
        .then_with(|| other.totals.total_tokens.cmp(&self.totals.total_tokens))
        .then_with(|| other.latest_activity.cmp(&self.latest_activity))
        .then_with(|| self.id.cmp(&other.id))
    }
}

/// Short display form of a session id: ids over 12 characters keep the first 4
/// and last 8 (`019f...1e92b191`).
pub fn short_session_id(value: &str) -> String {
    let trimmed = value.trim();
    let count = trimmed.chars().count();
    if count <= 12 {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(4).collect();
    let suffix: String = trimmed.chars().skip(count - 8).collect();
    format!("{prefix}...{suffix}")
}

/// Label for a session without a thread name, and the masked label under
/// Hide personal information. The session id is not personal data.
pub fn untitled_session_label(session_id: &str) -> String {
    format!("Session {}", short_session_id(session_id))
}

/// Per-project usage aggregate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUsage {
    pub id: String,
    pub display_name: String,
    pub path: Option<String>,
    pub totals: UsageTotals,
    pub cost_estimate: CostEstimate,
    pub session_count: u32,
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    pub latest_activity: Option<DateTime<Utc>>,
    pub top_model: Option<String>,
    pub top_sessions: Vec<SessionUsage>,
    /// Explicit desktop ownership marks this as an independent chat, not a project.
    /// Presentation metadata only; totals and identity are unchanged.
    #[serde(default)]
    pub is_projectless: bool,
}

/// Complete workspaces snapshot published to the sidecar and presentation layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct CodexLocalProjectUsageSnapshot {
    #[cfg_attr(feature = "ts", ts(as = "String"))]
    pub updated_at: DateTime<Utc>,
    pub history_days: u32,
    pub scope_signature: String,
    pub indexed_file_count: u32,
    pub skipped_file_count: u32,
    pub total: UsageTotals,
    /// All indexed conversations in the selected history window.
    #[serde(default)]
    pub sessions: Vec<SessionUsage>,
    pub projects: Vec<ProjectUsage>,
    pub daily: Vec<DailyPoint>,
    pub source_status: SourceStatus,
}

impl CodexLocalProjectUsageSnapshot {
    /// Strip paths/titles for presentation when hide-personal-info is on.
    /// Does not rewrite the sidecar.
    pub fn redact_for_privacy(&mut self) {
        for session in &mut self.sessions {
            session.display_title = untitled_session_label(&session.id);
            session.cwd = None;
        }
        let mut chat_number = 0usize;
        let mut workspace_number = 0usize;
        for project in &mut self.projects {
            if project.id == crate::codex_workspaces::CHATS_PROJECT_ID {
                project.display_name = crate::codex_workspaces::CHATS_DISPLAY_NAME.to_string();
            } else if project.is_projectless {
                // Numbered in list order; the chat title may name a private topic.
                chat_number += 1;
                project.display_name = format!("Chat {chat_number}");
            } else {
                // Distinct numbers keep same-named projects apart once their paths are hidden.
                workspace_number += 1;
                project.display_name = format!("Workspace #{workspace_number}");
            }
            project.path = None;
            for session in &mut project.top_sessions {
                session.display_title = untitled_session_label(&session.id);
                session.cwd = None;
            }
        }
    }
}

#[cfg(test)]
mod tests;
