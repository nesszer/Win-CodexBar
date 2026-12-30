//! Muse's own local-log usage views for the shared local usage loader.

use std::sync::atomic::{AtomicBool, Ordering};

use codexbar_base::cost_reporting_period::CostReportingPeriod;
use codexbar_base::locale;
use codexbar_base::spend_contract::LocalTokenHistorySummary;

use crate::local_usage_summary::{
    OwnLogChart, OwnLogDay, OwnLogUsage, ProviderLocalUsageSummary, muse_local_usage_summary,
    muse_period_report,
};
use crate::providers::muse::local_usage;

pub struct MuseUsageViews;

pub static MUSE_USAGE_VIEWS: MuseUsageViews = MuseUsageViews;

impl OwnLogUsage for MuseUsageViews {
    fn spend_source_name(&self) -> &'static str {
        "local Muse logs"
    }

    fn history(&self, days: u32) -> LocalTokenHistorySummary {
        local_usage::scan(days, None).into()
    }

    fn summary(
        &self,
        period: CostReportingPeriod,
        cancel: Option<&AtomicBool>,
    ) -> Option<ProviderLocalUsageSummary> {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return None;
        }
        let report = local_usage::scan(30, cancel);
        let period_report = muse_period_report(period, &report, cancel);
        muse_local_usage_summary(&report, &period_report, period, locale::current_language())
    }

    fn chart(&self, period: CostReportingPeriod, cancel: Option<&AtomicBool>) -> OwnLogChart {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return OwnLogChart {
                days: Vec::new(),
                tokens: Vec::new(),
                incomplete: true,
                summary: None,
            };
        }
        let report = local_usage::scan(30, cancel);
        let days = report
            .daily
            .iter()
            .map(|day| OwnLogDay {
                date: day.day.clone(),
                cost_usd: day.cost_usd,
                unpriced_count: day.unpriced_count,
            })
            .collect();
        let tokens = local_usage::token_history_slots(&report, 30);
        let period_report = muse_period_report(period, &report, cancel);
        let summary =
            muse_local_usage_summary(&report, &period_report, period, locale::current_language());
        OwnLogChart {
            days,
            tokens,
            incomplete: !report.is_complete(),
            summary,
        }
    }
}
