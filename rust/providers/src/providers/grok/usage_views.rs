//! Grok's own local-log usage views for the shared local usage loader.

use std::sync::atomic::{AtomicBool, Ordering};

use codexbar_base::cost_reporting_period::CostReportingPeriod;
use codexbar_base::locale;
use codexbar_base::spend_contract::{LocalHistoryCoverage, LocalTokenHistorySummary};

use crate::local_usage_summary::{
    OwnLogChart, OwnLogDay, OwnLogUsage, ProviderLocalUsageSummary, grok_local_usage_summary,
    grok_period_summary, grok_token_history_slots,
};
use crate::providers::grok::local_sessions;

pub struct GrokUsageViews;

pub static GROK_USAGE_VIEWS: GrokUsageViews = GrokUsageViews;

impl OwnLogUsage for GrokUsageViews {
    fn spend_source_name(&self) -> &'static str {
        "local Grok sessions"
    }

    fn history(&self, days: u32) -> LocalTokenHistorySummary {
        local_sessions::summarize(days).history()
    }

    fn summary(
        &self,
        period: CostReportingPeriod,
        cancel: Option<&AtomicBool>,
    ) -> Option<ProviderLocalUsageSummary> {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return None;
        }
        let thirty_day = local_sessions::summarize(30);
        let today = local_sessions::summarize(1);
        let period_report = grok_period_summary(period, &thirty_day, cancel);
        grok_local_usage_summary(
            &thirty_day,
            &today,
            &period_report,
            period,
            locale::current_language(),
        )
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
        let report = local_sessions::summarize(30);
        let today = local_sessions::summarize(1);
        let days = report
            .daily
            .iter()
            .map(|day| OwnLogDay {
                date: day.day.clone(),
                cost_usd: day.cost_usd,
                unpriced_count: day.unpriced_count,
            })
            .collect();
        let tokens = grok_token_history_slots(&report, 30);
        let period_report = grok_period_summary(period, &report, cancel);
        let summary = grok_local_usage_summary(
            &report,
            &today,
            &period_report,
            period,
            locale::current_language(),
        );
        OwnLogChart {
            days,
            tokens,
            incomplete: report.coverage != LocalHistoryCoverage::Complete,
            summary,
        }
    }
}
