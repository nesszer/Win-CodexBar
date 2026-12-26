use chrono::Utc;

use super::{CostScanner, CostSummary};
use crate::core::CostScanOptions;
use crate::cost_reporting_period::CostReportingPeriod;

/// The three Codex windows the Usage & Spend views show.
pub struct CodexSpendWindows<T = CostSummary> {
    pub seven: T,
    pub thirty: T,
    pub selected: T,
}

/// Scans the 7-day, 30-day and selected-period Codex windows.
///
/// The widest of {30 days, selected period} runs first with the caller's
/// options and fills the shared cache. If that scan reports coverage
/// established, the other windows run with the default refresh debounce and
/// answer from the cache. If it does not, the other windows keep the caller's
/// options, and the widest window is scanned once more at the end with the
/// caller's options. That final result is returned for the widest window: as
/// `selected`, or as `thirty` when 30 days is the widest. A complete cache
/// therefore costs exactly one non-debounced scan.
pub fn scan_codex_spend_windows(
    period: CostReportingPeriod,
    options: CostScanOptions,
) -> CodexSpendWindows {
    scan_codex_spend_windows_with(
        period,
        options,
        |window, window_options| {
            CostScanner::for_period(window)
                .with_options(window_options)
                .scan_codex()
        },
        |summary| summary.history_coverage_established,
    )
}

pub(super) fn scan_codex_spend_windows_with<T: Clone>(
    period: CostReportingPeriod,
    options: CostScanOptions,
    scan: impl Fn(CostReportingPeriod, CostScanOptions) -> T,
    coverage_established: impl Fn(&T) -> bool,
) -> CodexSpendWindows<T> {
    let thirty_days = CostReportingPeriod::Rolling(30);
    let selected_is_widest = period.scan_days(Utc::now()) > 30;
    let widest_window = if selected_is_widest {
        period
    } else {
        thirty_days
    };
    let widest = scan(widest_window, options);
    let widest_established = coverage_established(&widest);
    let later_options = if widest_established {
        CostScanOptions {
            refresh_min_interval_secs: CostScanOptions::default().refresh_min_interval_secs,
            ..options
        }
    } else {
        options
    };
    let seven = scan(CostReportingPeriod::Rolling(7), later_options);
    let thirty = if selected_is_widest {
        scan(thirty_days, later_options)
    } else {
        widest.clone()
    };
    let selected = match period {
        CostReportingPeriod::Rolling(7) => seven.clone(),
        CostReportingPeriod::Rolling(30) => thirty.clone(),
        _ if selected_is_widest => widest,
        _ => scan(period, later_options),
    };
    if widest_established {
        return CodexSpendWindows {
            seven,
            thirty,
            selected,
        };
    }
    let rescan = scan(widest_window, options);
    if selected_is_widest {
        CodexSpendWindows {
            seven,
            thirty,
            selected: rescan,
        }
    } else {
        let selected = match period {
            CostReportingPeriod::Rolling(30) => rescan.clone(),
            _ => selected,
        };
        CodexSpendWindows {
            seven,
            thirty: rescan,
            selected,
        }
    }
}
