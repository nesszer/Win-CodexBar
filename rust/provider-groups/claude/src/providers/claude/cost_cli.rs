//! Claude's `codexbar cost` extension (upstream #5026): conversation and
//! project rows for `--group-by`. The rows come from the same
//! de-duplicated transcript records as the Claude total, so sessions and
//! projects sum to it. Pi/OMP-compatible usage merged into the Claude
//! summary has no native session: session grouping omits it with a notice,
//! and project grouping folds it into the unnamed project as one row.
//!
//! JSON output is unchanged: Claude keeps no `projects` array.

use chrono::Local;
use std::sync::atomic::AtomicBool;

use crate::codex_workspaces::short_session_id;
use crate::core::{CostCliExtension, CostGroupedReportContext, CostGrouping, format_count};
use crate::cost_scanner::{
    ClaudeProjectBreakdown, ClaudeSessionBreakdown, ClaudeUsageTotals, CostScanner, CostSummary,
};
use crate::locale::LocaleKey;

/// The Claude cost extension that `dispatch` hands to `codexbar cost`.
pub static CLAUDE_COST_CLI: ClaudeCostCli = ClaudeCostCli;

/// Renders Claude's `--group-by project` and `--group-by session` reports.
pub struct ClaudeCostCli;

/// Same estimate disclaimer the Pi report prints; Claude rows are local-log
/// estimates too, never a subscription bill.
const COST_HINT: &str = "  Estimated from local logs · may differ from your bill";
/// The CLI scans once and exits; nothing catches up afterwards, so the notice
/// only says some history was unreadable.
const PARTIAL_NOTICE: &str = "  Coverage: partial (some local history could not be read)";
const PI_OMITTED_NOTICE: &str = "  Session grouping shows native Claude conversations only; Pi/OMP usage is omitted from this view.";

impl CostCliExtension for ClaudeCostCli {
    fn grouped_report(
        &self,
        grouping: CostGrouping,
        context: &CostGroupedReportContext<'_>,
    ) -> Option<Vec<String>> {
        Some(match grouping {
            CostGrouping::Project => render_project_lines(context),
            CostGrouping::Session => render_session_lines(context),
        })
    }

    fn local_cost_scan(
        &self,
        scanner: CostScanner,
        cancel: Option<&AtomicBool>,
    ) -> Option<CostSummary> {
        Some(scanner.scan_claude_with_cancel(cancel))
    }

    fn local_estimate_note_key(&self) -> LocaleKey {
        LocaleKey::PanelEstimatedFromLocalLogsClaude
    }

    fn unknown_model_pricing_provider(&self) -> Option<&'static str> {
        Some("anthropic")
    }
}

/// Cost cell: `—` when no request had a price, `~` when some did not.
fn cost_text(totals: &ClaudeUsageTotals) -> String {
    if totals.requests <= totals.unpriced_requests {
        "—".to_string()
    } else if totals.unpriced_requests > 0 {
        format!("~${:.2} partial", totals.cost_usd)
    } else {
        format!("${:.2}", totals.cost_usd)
    }
}

/// Name shown for a project in the text output. Under Hide personal info a
/// folder name or path can identify the user, so a project with a location
/// is shown by its position instead; the unnamed project keeps its label.
fn project_label(
    index: usize,
    project: &ClaudeProjectBreakdown,
    hide_personal_info: bool,
) -> String {
    if hide_personal_info && project.path.is_some() {
        format!("Project {}", index + 1)
    } else {
        project.name()
    }
}

/// Label shown for a conversation. Under Hide personal info the session id
/// can be recovered from the transcript path (`alice/audit`), so rows are
/// numbered in display order instead; the internal session key is unchanged.
fn session_label(index: usize, session: &ClaudeSessionBreakdown, hide: bool) -> String {
    if hide {
        (index + 1).to_string()
    } else {
        short_session_id(&session.session_id)
    }
}

/// Model names for a conversation, like the Pi `sessionModelLabel`.
fn session_model_label(models: &[String]) -> String {
    match models {
        [] => "Unknown model".to_string(),
        [only] => only.clone(),
        [first, rest @ ..] => format!(
            "{first} +{} model{}",
            rest.len(),
            if rest.len() > 1 { "s" } else { "" }
        ),
    }
}

/// "<model> · <last activity>" in local time, like the Pi session detail line.
fn session_detail(session: &ClaudeSessionBreakdown) -> String {
    let model = session_model_label(&session.models);
    match session.last_activity {
        Some(activity) => format!(
            "{model} · {}",
            activity.with_timezone(&Local).format("%b %-d, %H:%M")
        ),
        None => model,
    }
}

fn render_session_lines(context: &CostGroupedReportContext<'_>) -> Vec<String> {
    let summary = context.summary;
    let mut lines = vec![format!("  Conversations ({}):", context.period_label)];
    if summary.claude_sessions.is_empty() {
        lines.push("  —".to_string());
    }
    for (index, session) in summary.claude_sessions.iter().enumerate() {
        let totals = &session.totals;
        lines.push(format!(
            "  Session {}: {} · {} tokens · {} requests",
            session_label(index, session, context.hide_personal_info),
            cost_text(totals),
            format_count(totals.total_tokens()),
            format_count(u64::from(totals.requests)),
        ));
        lines.push(format!("    {}", session_detail(session)));
    }
    if summary.claude_pi_merged {
        lines.push(PI_OMITTED_NOTICE.to_string());
    }
    push_footer(&mut lines, summary);
    lines
}

fn render_project_lines(context: &CostGroupedReportContext<'_>) -> Vec<String> {
    let summary = context.summary;
    let hide = context.hide_personal_info;
    let mut lines = vec![format!("  Projects ({}):", context.period_label)];
    if summary.claude_projects.is_empty() {
        lines.push("  —".to_string());
    }
    for (index, project) in summary.claude_projects.iter().enumerate() {
        lines.push(format!(
            "  {}: {} · {} tokens",
            project_label(index, project, hide),
            cost_text(&project.totals),
            format_count(project.totals.total_tokens()),
        ));
        if !hide && let Some(path) = project.path.as_deref() {
            lines.push(format!("    {path}"));
        }
    }
    push_footer(&mut lines, summary);
    lines
}

fn push_footer(lines: &mut Vec<String>, summary: &CostSummary) {
    // Same wording as the default report's note; grouped rows exclude these
    // requests too.
    if summary.incomplete_request_count > 0 {
        lines.push(format!(
            "  Incomplete: {} requests lacked final usage and were excluded from tokens and cost.",
            summary.incomplete_request_count
        ));
    }
    if !summary.history_coverage_established {
        lines.push(PARTIAL_NOTICE.to_string());
    }
    lines.push(COST_HINT.to_string());
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::{CLAUDE_COST_CLI, session_model_label};
    use crate::core::{CostCliExtension, CostGroupedReportContext, CostGrouping};
    use crate::cost_scanner::{
        ClaudeProjectBreakdown, ClaudeSessionBreakdown, ClaudeUsageTotals, CostSummary,
    };

    const SESSION_ID: &str = "9f1c2d3e-4a5b-4c6d-8e9f-0a1b2c3d4e5f";
    const ALPHA: &str = "C:/src/alpha";
    const ACTIVITY: i64 = 1_750_000_000;
    const HINT: &str = "  Estimated from local logs · may differ from your bill";

    fn summary() -> CostSummary {
        CostSummary {
            history_coverage_established: true,
            claude_sessions: vec![ClaudeSessionBreakdown {
                session_id: SESSION_ID.to_string(),
                cwd: Some(ALPHA.to_string()),
                models: vec!["claude-sonnet-4-6".to_string()],
                last_activity: Some(Utc.timestamp_opt(ACTIVITY, 0).unwrap()),
                totals: ClaudeUsageTotals {
                    input_tokens: 1000,
                    output_tokens: 300,
                    cache_tokens: 200,
                    cost_usd: 1.5,
                    requests: 4,
                    ..Default::default()
                },
            }],
            claude_projects: vec![
                ClaudeProjectBreakdown {
                    path: Some(ALPHA.to_string()),
                    totals: ClaudeUsageTotals {
                        cost_usd: 7.5,
                        requests: 4,
                        input_tokens: 7000,
                        output_tokens: 500,
                        cache_tokens: 500,
                        ..Default::default()
                    },
                },
                ClaudeProjectBreakdown {
                    path: None,
                    totals: ClaudeUsageTotals {
                        input_tokens: 2000,
                        requests: 2,
                        unpriced_requests: 2,
                        ..Default::default()
                    },
                },
            ],
            ..Default::default()
        }
    }

    fn render(grouping: CostGrouping, summary: &CostSummary, hide: bool) -> Vec<String> {
        CLAUDE_COST_CLI
            .grouped_report(
                grouping,
                &CostGroupedReportContext {
                    summary,
                    history_days: 30,
                    period_label: "Last 30 days",
                    hide_personal_info: hide,
                },
            )
            .expect("claude grouped report")
    }

    #[test]
    fn grouped_reports_keep_the_excluded_request_note_and_neutral_coverage() {
        let mut summary = summary();
        summary.incomplete_request_count = 2;
        summary.history_coverage_established = false;
        for grouping in [CostGrouping::Session, CostGrouping::Project] {
            let lines = render(grouping, &summary, false);
            assert!(
                lines.contains(
                    &"  Incomplete: 2 requests lacked final usage and were excluded from tokens and cost."
                        .to_string()
                ),
                "{lines:?}"
            );
            assert!(lines.contains(
                &"  Coverage: partial (some local history could not be read)".to_string()
            ));
        }
        let clean = render(CostGrouping::Project, &self::summary(), false);
        assert!(!clean.iter().any(|line| line.starts_with("  Incomplete:")));
    }

    #[test]
    fn renders_claude_session_rows_with_short_id_model_and_time() {
        let lines = render(CostGrouping::Session, &summary(), false);
        assert_eq!(lines[0], "  Conversations (Last 30 days):");
        assert!(
            lines.contains(
                &"  Session 9f1c...2c3d4e5f: $1.50 · 1,500 tokens · 4 requests".to_string()
            ),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("    claude-sonnet-4-6 · "))
        );
        assert_eq!(lines.last().map(String::as_str), Some(HINT));
    }

    #[test]
    fn renders_claude_project_rows_with_path_and_unknown_project() {
        let lines = render(CostGrouping::Project, &summary(), false);
        assert_eq!(lines[0], "  Projects (Last 30 days):");
        assert!(lines.contains(&"  alpha: $7.50 · 8,000 tokens".to_string()));
        assert!(lines.contains(&format!("    {ALPHA}")));
        assert!(lines.contains(&"  Unknown project: — · 2,000 tokens".to_string()));
        assert_eq!(lines.last().map(String::as_str), Some(HINT));
    }

    #[test]
    fn hide_personal_info_drops_paths_and_folder_names() {
        let lines = render(CostGrouping::Project, &summary(), true);
        let text = lines.join("\n");
        assert!(!text.contains(ALPHA));
        assert!(!text.contains("alpha"));
        assert!(lines.contains(&"  Project 1: $7.50 · 8,000 tokens".to_string()));
        assert!(lines.contains(&"  Unknown project: — · 2,000 tokens".to_string()));
    }

    #[test]
    fn hide_personal_info_replaces_path_derived_session_ids() {
        let mut summary = summary();
        summary.claude_sessions[0].session_id = "alice/audit".to_string();
        let hidden = render(CostGrouping::Session, &summary, true).join("\n");
        assert!(
            hidden.contains("  Session 1: $1.50 · 1,500 tokens · 4 requests"),
            "{hidden}"
        );
        assert!(!hidden.contains("alice"));
        assert!(!hidden.contains("audit"));
        let shown = render(CostGrouping::Session, &summary, false).join("\n");
        assert!(shown.contains("  Session alice/audit: $1.50 · 1,500 tokens · 4 requests"));
    }

    #[test]
    fn a_group_whose_cost_cannot_be_summed_shows_unavailable_not_inf() {
        let mut summary = summary();
        summary.claude_sessions[0].totals.cost_usd = f64::MAX;
        summary.claude_sessions[0].totals.requests = 2;
        summary.claude_sessions[0].totals.unpriced_requests = 2;
        summary.claude_projects[0].totals.cost_usd = f64::MAX;
        summary.claude_projects[0].totals.requests = 2;
        summary.claude_projects[0].totals.unpriced_requests = 2;
        for grouping in [CostGrouping::Session, CostGrouping::Project] {
            let text = render(grouping, &summary, false).join("\n");
            assert!(text.contains("—"), "{text}");
            assert!(!text.contains("inf"), "{text}");
        }
    }

    #[test]
    fn session_grouping_warns_when_pi_usage_was_merged() {
        let mut summary = summary();
        summary.claude_pi_merged = true;
        let lines = render(CostGrouping::Session, &summary, false).join("\n");
        assert!(
            lines.contains("Pi/OMP usage is omitted from this view"),
            "{lines}"
        );
        let projects = render(CostGrouping::Project, &summary, false).join("\n");
        assert!(!projects.contains("Pi/OMP usage is omitted"), "{projects}");
    }

    #[test]
    fn model_label_names_the_top_model_and_counts_the_rest() {
        assert_eq!(session_model_label(&[]), "Unknown model");
        assert_eq!(
            session_model_label(&["claude-sonnet-4-6".to_string()]),
            "claude-sonnet-4-6"
        );
        assert_eq!(
            session_model_label(&[
                "claude-sonnet-4-6".to_string(),
                "claude-opus-4-1".to_string()
            ]),
            "claude-sonnet-4-6 +1 model"
        );
    }
}
