//! Pi's `codexbar cost` extension (upstream #5025): conversation and project
//! rows for `--group-by` and the `projects` JSON array. The rows come from
//! the same counted entries as the Pi total.
//!
//! Deliberate differences from upstream: model IDs print as stored (no display
//! names), each conversation keeps its title line, and project JSON has no
//! `daily` or `modelBreakdowns` arrays.

use chrono::Local;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

use crate::codex_workspaces::short_session_id;
use crate::core::{CostCliExtension, CostGroupedReportContext, CostGrouping, format_count};
use crate::cost_scanner::{CostScanner, CostSummary};
use crate::{PiProjectBreakdown, PiSessionBreakdown, PiUsageTotals};

pub static PI_COST_CLI: PiCostCli = PiCostCli;

pub struct PiCostCli;

/// Pi's estimate disclaimer (upstream `ProviderDescriptor.estimateDisclaimer`).
/// The Codex hint is not shown for Pi.
const COST_HINT: &str = "  Estimated from local logs · may differ from your bill";
const PARTIAL_NOTICE: &str = "  Coverage: partial (cost history catch-up in progress)";

impl CostCliExtension for PiCostCli {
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
        Some(scanner.scan_pi_with_cancel(cancel))
    }

    fn json_fields(
        &self,
        summary: &CostSummary,
        hide_personal_info: bool,
    ) -> Vec<(&'static str, Value)> {
        let projects = summary
            .pi_projects
            .iter()
            .enumerate()
            .map(|(index, project)| project_json(index, project, hide_personal_info))
            .collect();
        vec![("projects", Value::Array(projects))]
    }
}

/// Cost cell: `—` when no request had a price, `~` when some did not.
fn cost_text(totals: &PiUsageTotals) -> String {
    if totals.requests <= totals.unpriced_requests {
        "—".to_string()
    } else if totals.unpriced_requests > 0 {
        format!("~${:.2} partial", totals.cost_usd)
    } else {
        format!("${:.2}", totals.cost_usd)
    }
}

/// Name shown for a project in the text and JSON output. Under Hide personal
/// info a folder name or path can identify the user, so a project with a
/// location is shown by its position instead.
fn project_label(index: usize, project: &PiProjectBreakdown, hide_personal_info: bool) -> String {
    let has_location = project.path.is_some() || project.slug.is_some();
    if hide_personal_info && has_location {
        format!("Project {}", index + 1)
    } else {
        project.name()
    }
}

fn project_json(index: usize, project: &PiProjectBreakdown, hide_personal_info: bool) -> Value {
    let totals = &project.totals;
    let cost = (totals.requests > totals.unpriced_requests).then_some(totals.cost_usd);
    let path = if hide_personal_info {
        None
    } else {
        project.path.clone()
    };
    json!({
        "name": project_label(index, project, hide_personal_info),
        "path": path,
        "totalTokens": totals.total_tokens(),
        "totalCost": cost,
        "sources": [],
    })
}

/// Model names for a conversation, like upstream's `sessionModelLabel`.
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

/// "<model> · <last activity>" in local time, like upstream's session detail line.
fn session_detail(session: &PiSessionBreakdown) -> String {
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
    if summary.pi_sessions.is_empty() {
        lines.push("  —".to_string());
    }
    for session in &summary.pi_sessions {
        let totals = &session.totals;
        lines.push(format!(
            "  Session {}: {} · {} tokens · {} requests",
            short_session_id(&session.session_id),
            cost_text(totals),
            format_count(totals.total_tokens()),
            format_count(u64::from(totals.requests)),
        ));
        lines.push(format!("    {}", session_detail(session)));
        if !context.hide_personal_info
            && let Some(title) = session.title.as_deref()
        {
            lines.push(format!("    {title}"));
        }
    }
    push_footer(&mut lines, summary);
    lines
}

fn render_project_lines(context: &CostGroupedReportContext<'_>) -> Vec<String> {
    let summary = context.summary;
    let hide = context.hide_personal_info;
    let mut lines = vec![format!("  Projects ({}):", context.period_label)];
    if summary.pi_projects.is_empty() {
        lines.push("  —".to_string());
    }
    for (index, project) in summary.pi_projects.iter().enumerate() {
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
    if !summary.history_coverage_established {
        lines.push(PARTIAL_NOTICE.to_string());
    }
    lines.push(COST_HINT.to_string());
}

#[cfg(test)]
mod tests {
    use chrono::{Local, TimeZone, Utc};
    use serde_json::Value;

    use super::{PI_COST_CLI, session_model_label};
    use crate::core::{CostCliExtension, CostGroupedReportContext, CostGrouping};
    use crate::cost_scanner::CostSummary;
    use crate::{PiProjectBreakdown, PiSessionBreakdown, PiUsageTotals};

    const SESSION_ID: &str = "2f9c1d4e-7a3b-4c6d-9e8f-0a1b2c3d4e5f";
    const ALPHA: &str = "/Users/test/projects/alpha";
    const ACTIVITY: i64 = 1_750_000_000;
    const HINT: &str = "  Estimated from local logs · may differ from your bill";

    fn activity_text() -> String {
        Utc.timestamp_opt(ACTIVITY, 0)
            .unwrap()
            .with_timezone(&Local)
            .format("%b %-d, %H:%M")
            .to_string()
    }

    fn summary() -> CostSummary {
        let alpha_totals = PiUsageTotals {
            input_tokens: 1000,
            output_tokens: 300,
            cache_read_tokens: 200,
            cost_usd: 1.5,
            requests: 4,
            ..Default::default()
        };
        let unknown_totals = PiUsageTotals {
            input_tokens: 2000,
            requests: 2,
            unpriced_requests: 2,
            ..Default::default()
        };
        CostSummary {
            history_coverage_established: true,
            pi_sessions: vec![PiSessionBreakdown {
                session_id: SESSION_ID.to_string(),
                title: Some("Refactor parser".to_string()),
                project_path: Some(ALPHA.to_string()),
                project_slug: None,
                models: vec!["gpt-5.4".to_string()],
                last_activity: Some(Utc.timestamp_opt(ACTIVITY, 0).unwrap()),
                totals: alpha_totals,
            }],
            pi_projects: vec![
                PiProjectBreakdown {
                    path: Some(ALPHA.to_string()),
                    slug: None,
                    totals: PiUsageTotals {
                        cost_usd: 7.5,
                        requests: 4,
                        input_tokens: 7000,
                        ..Default::default()
                    },
                },
                PiProjectBreakdown {
                    path: None,
                    slug: None,
                    totals: unknown_totals,
                },
            ],
            ..Default::default()
        }
    }

    fn render_with_label(
        grouping: CostGrouping,
        summary: &CostSummary,
        hide: bool,
        label: &str,
    ) -> Vec<String> {
        PI_COST_CLI
            .grouped_report(
                grouping,
                &CostGroupedReportContext {
                    summary,
                    history_days: 30,
                    period_label: label,
                    hide_personal_info: hide,
                },
            )
            .expect("pi grouped report")
    }

    fn render(grouping: CostGrouping, summary: &CostSummary, hide: bool) -> Vec<String> {
        render_with_label(grouping, summary, hide, "Last 30 days")
    }

    fn projects_of(summary: &CostSummary, hide: bool) -> Value {
        PI_COST_CLI
            .json_fields(summary, hide)
            .into_iter()
            .find(|(key, _)| *key == "projects")
            .map(|(_, value)| value)
            .expect("projects field")
    }

    #[test]
    fn renders_pi_session_rows_with_model_time_and_title() {
        let lines = render(CostGrouping::Session, &summary(), false);
        assert_eq!(lines[0], "  Conversations (Last 30 days):");
        assert!(
            lines.contains(
                &"  Session 2f9c...2c3d4e5f: $1.50 · 1,500 tokens · 4 requests".to_string()
            )
        );
        assert!(lines.contains(&format!("    gpt-5.4 · {}", activity_text())));
        assert!(lines.contains(&"    Refactor parser".to_string()));
        assert_eq!(lines.last().map(String::as_str), Some(HINT));
        assert!(
            !lines
                .iter()
                .any(|line| line.contains("Not a subscription bill"))
        );
    }

    #[test]
    fn renders_pi_project_rows_with_path_and_unknown_project() {
        let lines = render(CostGrouping::Project, &summary(), false);
        assert_eq!(lines[0], "  Projects (Last 30 days):");
        assert!(lines.contains(&"  alpha: $7.50 · 7,000 tokens".to_string()));
        assert!(lines.contains(&format!("    {ALPHA}")));
        assert!(lines.contains(&"  Unknown project: — · 2,000 tokens".to_string()));
        assert!(!lines.iter().any(|line| line.starts_with("  - ")));
        assert_eq!(lines.last().map(String::as_str), Some(HINT));
    }

    #[test]
    fn period_label_comes_from_the_report_period() {
        let summary = summary();
        let all = render_with_label(CostGrouping::Session, &summary, false, "All");
        assert_eq!(all[0], "  Conversations (All):");
        let month = render_with_label(CostGrouping::Project, &summary, false, "Month to date");
        assert_eq!(month[0], "  Projects (Month to date):");
    }

    #[test]
    fn hide_personal_info_drops_paths_titles_and_folder_names() {
        let lines = render(CostGrouping::Project, &summary(), true);
        let text = lines.join("\n");
        assert!(!text.contains(ALPHA));
        assert!(!text.contains("alpha"));
        assert!(lines.contains(&"  Project 1: $7.50 · 7,000 tokens".to_string()));
        assert!(lines.contains(&"  Unknown project: — · 2,000 tokens".to_string()));
        let sessions = render(CostGrouping::Session, &summary(), true).join("\n");
        assert!(!sessions.contains("Refactor parser"));
    }

    #[test]
    fn json_projects_array_is_pi_only_and_has_upstream_keys() {
        let summary = summary();
        let fields = PI_COST_CLI.json_fields(&summary, false);
        assert!(fields.iter().all(|(key, _)| *key != "sessions"));
        let projects = projects_of(&summary, false);
        let first = &projects[0];
        let mut keys: Vec<&str> = first
            .as_object()
            .expect("project object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["name", "path", "sources", "totalCost", "totalTokens"]
        );
        assert_eq!(first["name"], Value::from("alpha"));
        assert_eq!(first["path"], Value::from(ALPHA));
        assert_eq!(first["totalTokens"], Value::from(7000u64));
        assert_eq!(first["totalCost"], Value::from(7.5));
        assert_eq!(first["sources"], Value::Array(Vec::new()));
        assert_eq!(projects[1]["name"], Value::from("Unknown project"));
        assert_eq!(projects[1]["path"], Value::Null);
        assert_eq!(projects[1]["totalCost"], Value::Null);
    }

    #[test]
    fn json_hide_personal_info_withholds_paths_and_folder_names() {
        let summary = summary();
        let projects = projects_of(&summary, true);
        assert_eq!(projects[0]["name"], Value::from("Project 1"));
        assert_eq!(projects[0]["path"], Value::Null);
        assert_eq!(projects[1]["name"], Value::from("Unknown project"));
        let text = projects.to_string();
        assert!(!text.contains(ALPHA));
        assert!(!text.contains("alpha"));
    }

    #[test]
    fn model_label_names_the_top_model_and_counts_the_rest() {
        assert_eq!(session_model_label(&[]), "Unknown model");
        assert_eq!(session_model_label(&["gpt-5.4".to_string()]), "gpt-5.4");
        assert_eq!(
            session_model_label(&["gpt-5.4".to_string(), "claude".to_string()]),
            "gpt-5.4 +1 model"
        );
        assert_eq!(
            session_model_label(&[
                "gpt-5.4".to_string(),
                "claude".to_string(),
                "gpt-x".to_string()
            ]),
            "gpt-5.4 +2 models"
        );
    }
}
