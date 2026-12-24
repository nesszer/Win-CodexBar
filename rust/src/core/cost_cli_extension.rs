//! Provider-owned extensions to the `codexbar cost` command.
//!
//! The shared command renders the common per-provider report. A provider that
//! offers more (grouped reports, a coverage notice, or an exclusive mode that
//! replaces the report) implements [`CostCliExtension`] in its own module and
//! registers it in `providers::dispatch::cost_cli_extension_for`. Providers without an
//! extension get the shared "not available" output.

use futures::future::LocalBoxFuture;
use std::sync::atomic::AtomicBool;

use super::ProviderId;
use crate::cost_scanner::{CostScanner, CostSummary};
use crate::locale::LocaleKey;

/// A grouped text report requested with `--group-by`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostGrouping {
    Project,
    Session,
}

/// When an exclusive mode runs relative to reporting-period resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostCliMode {
    /// Runs before the reporting period is resolved; saved settings and the
    /// saved cost period never apply.
    BeforePeriod,
    /// Runs on the resolved period's day window. All needs an explicit
    /// `--days`, because the window must be 1...365 days.
    BoundedWindow,
}

/// Provider-neutral view of the `cost` arguments an exclusive mode inspects.
pub struct CostCliInvocation<'a> {
    /// The raw `--provider` value.
    pub provider_arg: Option<&'a str>,
    /// The resolved provider selection.
    pub providers: &'a [ProviderId],
    pub json: bool,
    pub pretty: bool,
    pub days: Option<u32>,
    pub period_set: bool,
    pub group_by_set: bool,
    pub remote: Option<&'a str>,
    pub summary_only: bool,
    pub identified_only: bool,
    pub identified_end: Option<i64>,
}

/// Inputs for one provider's grouped text report.
pub struct CostGroupedReportContext<'a> {
    pub summary: &'a CostSummary,
    /// Rolling history window in days (1...365).
    pub history_days: u32,
    /// The reporting period's label ("Last 30 days", "All"), the same text the report title uses.
    pub period_label: &'a str,
    pub hide_personal_info: bool,
}

pub trait CostCliExtension: Sync {
    /// The exclusive mode these arguments select, if this extension owns one.
    /// An exclusive mode replaces the whole report and validates the provider
    /// selection itself, so its errors stay owned by the provider.
    fn exclusive_mode(&self, _invocation: &CostCliInvocation<'_>) -> Option<CostCliMode> {
        None
    }

    /// Runs a mode returned by [`Self::exclusive_mode`]. `window_days` is the
    /// resolved day window for [`CostCliMode::BoundedWindow`], `None` otherwise.
    fn run_exclusive_mode<'a>(
        &'a self,
        _mode: CostCliMode,
        _invocation: &'a CostCliInvocation<'a>,
        _window_days: Option<u32>,
    ) -> LocalBoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { anyhow::bail!("this cost mode is not supported") })
    }

    /// Text lines for a grouped report, or `None` when this provider does not
    /// support the grouping.
    fn grouped_report(
        &self,
        _grouping: CostGrouping,
        _context: &CostGroupedReportContext<'_>,
    ) -> Option<Vec<String>> {
        None
    }

    /// A line appended to the default text report, such as a notice that the
    /// local history scan has not yet covered the window.
    fn coverage_notice(&self, _summary: &CostSummary) -> Option<&'static str> {
        None
    }

    /// Text appended to one model's line in the default report's `By model`
    /// block, such as its token counts or an unknown-token notice.
    fn model_token_detail(&self, _summary: &CostSummary, _model: &str) -> Option<String> {
        None
    }

    /// Extra fields merged into the provider's default JSON cost payload.
    /// `hide_personal_info` is the app setting: privacy-sensitive values (paths, folder names) must be withheld when it is set.
    fn json_fields(
        &self,
        _summary: &CostSummary,
        _hide_personal_info: bool,
    ) -> Vec<(&'static str, serde_json::Value)> {
        Vec::new()
    }

    /// Scans this provider's local logs for the local usage summary, or
    /// `None` when this provider has no local cost history to scan.
    fn local_cost_scan(
        &self,
        _scanner: CostScanner,
        _cancel: Option<&AtomicBool>,
    ) -> Option<CostSummary> {
        None
    }

    /// Locale key for the estimate note under the local usage totals.
    fn local_estimate_note_key(&self) -> LocaleKey {
        LocaleKey::PanelEstimatedFromLocalLogs
    }

    /// Whether token totals are a floor while history coverage is incomplete.
    fn tokens_are_floor_without_history_coverage(&self) -> bool {
        false
    }

    /// The models.dev pricing provider to refresh when a scan finds unknown models.
    fn unknown_model_pricing_provider(&self) -> Option<&'static str> {
        None
    }
}

/// Formats a count with comma thousands separators.
pub fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && (chars.len() - i).is_multiple_of(3) {
            result.push(',');
        }
        result.push(*c);
    }
    result
}
