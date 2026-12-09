//! Pi's `codexbar cost` extension (upstream #5025): conversation and project
//! rows for `--group-by` and the `projects` JSON array. The rows come from
//! the same counted entries as the Pi total.

use serde_json::{Value, json};

use crate::codex_workspaces::short_session_id;
use crate::core::{CostCliExtension, CostGroupedReportContext, CostGrouping, format_count};
use crate::cost_scanner::CostSummary;
use crate::pi_session_cost::{PiProjectBreakdown, PiUsageTotals};

pub(crate) static PI_COST_CLI: PiCostCli = PiCostCli;

pub(crate) struct PiCostCli;

const COST_HINT: &str = "  Not a subscription bill or plan value · local usage × public API prices";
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

    fn json_fields(&self, summary: &CostSummary) -> Vec<(&'static str, Value)> {
        let projects = summary.pi_projects.iter().map(project_json).collect();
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

fn project_json(project: &PiProjectBreakdown) -> Value {
    let totals = &project.totals;
    let cost = (totals.requests > totals.unpriced_requests).then_some(totals.cost_usd);
    json!({
        "name": project.name(),
        "path": project.path,
        "inputTokens": totals.input_tokens,
        "outputTokens": totals.output_tokens,
        "cachedInputTokens": totals.cache_read_tokens.saturating_add(totals.cache_write_tokens),
        "totalTokens": totals.total_tokens(),
        "requestCount": totals.requests,
        "costUSD": cost,
        "sources": [],
    })
}

fn render_session_lines(context: &CostGroupedReportContext<'_>) -> Vec<String> {
    let summary = context.summary;
    let mut lines = vec![format!(
        "  Conversations (Last {} days):",
        context.history_days
    )];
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
    let mut lines = vec![format!("  Projects (Last {} days):", context.history_days)];
    if summary.pi_projects.is_empty() {
        lines.push("  —".to_string());
    }
    for (index, project) in summary.pi_projects.iter().enumerate() {
        let name = match project.path.as_deref() {
            None => crate::pi_session_cost::UNKNOWN_PROJECT_NAME.to_string(),
            // Hidden under Hide personal info: folder names can identify the user.
            Some(_) if context.hide_personal_info => format!("Project {}", index + 1),
            Some(_) => project.name(),
        };
        lines.push(format!(
            "  {name}: {} · {} tokens",
            cost_text(&project.totals),
            format_count(project.totals.total_tokens()),
        ));
        if !context.hide_personal_info
            && let Some(path) = project.path.as_deref()
        {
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
    use chrono::{TimeZone, Utc};
    use serde_json::Value;

    use super::PI_COST_CLI;
    use crate::core::{CostCliExtension, CostGroupedReportContext, CostGrouping};
    use crate::cost_scanner::CostSummary;
    use crate::pi_session_cost::{PiProjectBreakdown, PiSessionBreakdown, PiUsageTotals};

    const SESSION_ID: &str = "2f9c1d4e-7a3b-4c6d-9e8f-0a1b2c3d4e5f";
    const ALPHA: &str = "/Users/test/projects/alpha";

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
                last_activity: Some(Utc.timestamp_opt(1_750_000_000, 0).unwrap()),
                totals: alpha_totals.clone(),
            }],
            pi_projects: vec![
                PiProjectBreakdown {
                    path: Some(ALPHA.to_string()),
                    totals: PiUsageTotals {
                        cost_usd: 7.5,
                        requests: 4,
                        input_tokens: 7000,
                        ..Default::default()
                    },
                },
                PiProjectBreakdown {
                    path: None,
                    totals: unknown_totals,
                },
            ],
            ..Default::default()
        }
    }

    fn render(grouping: CostGrouping, summary: &CostSummary, hide: bool) -> Vec<String> {
        PI_COST_CLI
            .grouped_report(
                grouping,
                &CostGroupedReportContext {
                    summary,
                    history_days: 30,
                    hide_personal_info: hide,
                },
            )
            .expect("pi grouped report")
    }

    #[test]
    fn renders_pi_session_rows_with_title_and_short_id() {
        let lines = render(CostGrouping::Session, &summary(), false);
        assert_eq!(lines[0], "  Conversations (Last 30 days):");
        assert!(
            lines.contains(
                &"  Session 2f9c...2c3d4e5f: $1.50 · 1,500 tokens · 4 requests".to_string()
            )
        );
        assert!(lines.contains(&"    Refactor parser".to_string()));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("  Not a subscription bill or plan value · local usage × public API prices")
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
    fn json_projects_array_is_pi_only_and_has_no_sessions_key() {
        let summary = summary();
        let fields = PI_COST_CLI.json_fields(&summary);
        assert!(fields.iter().all(|(key, _)| *key != "sessions"));
        let projects = fields
            .iter()
            .find(|(key, _)| *key == "projects")
            .map(|(_, value)| value.clone())
            .expect("projects field");
        let first = &projects[0];
        assert_eq!(first["name"], Value::from("alpha"));
        assert_eq!(first["path"], Value::from(ALPHA));
        assert_eq!(first["totalTokens"], Value::from(7000u64));
        assert_eq!(first["sources"], Value::Array(Vec::new()));
        assert_eq!(projects[1]["path"], Value::Null);
    }
}
