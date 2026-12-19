//! Chart data for one provider, loaded on a worker thread: the chart snapshot, the OpenAI dashboard
//! cache and the quota burndown. The UI thread only reads the result.

use std::time::Instant;

use chrono::{DateTime, Utc};
use codexbar::core::{
    OpenAIDashboardCacheStore, PlanUtilizationHistoryEntry, PlanUtilizationSeriesName, ProviderId,
    QuotaBurndownModel, RateWindow as CoreRateWindow, load_persisted_history,
};
use codexbar::providers::chart::build_chart_snapshot;

use super::format::{format_cost, format_tokens, last_n};
use crate::panel::model::{self, Lane, WEEK_MINUTES, providers_from_values};
use crate::settings::SettingsWin;

pub const CHART_DAYS: usize = 30;
pub const USAGE_DAYS: usize = 14;

/// Everything the loader needs, read from the settings window on the UI thread.
pub struct Inputs {
    pub id: ProviderId,
    pub email: Option<String>,
    pub live: Option<CoreRateWindow>,
    pub session: Option<CoreRateWindow>,
    pub weekly: Option<CoreRateWindow>,
}

pub struct QuotaRow {
    pub range: String,
    pub tokens: String,
    pub cost: String,
}

pub struct DashboardData {
    pub credits: Vec<(String, f64)>,
    pub usage: Vec<(String, Vec<(String, f64)>)>,
}

pub struct ChartData {
    pub loaded_at: Instant,
    pub cost: Vec<(String, f64)>,
    pub tokens: Vec<(String, u64)>,
    pub tokens_incomplete: bool,
    pub incomplete: u32,
    pub quota: Vec<QuotaRow>,
    pub dashboard: Option<DashboardData>,
    pub burndown: Option<QuotaBurndownModel>,
}

/// Reads the provider's live windows and account email from the settings window.
pub fn inputs(s: &SettingsWin, id: ProviderId) -> Inputs {
    let provider = providers_from_values(&s.providers)
        .into_iter()
        .find(|p| p.id == id.cli_name());
    let Some(provider) = provider else {
        return Inputs {
            id,
            email: None,
            live: None,
            session: None,
            weekly: None,
        };
    };
    let secondary = provider
        .windows
        .iter()
        .find(|w| matches!(w.lane, Lane::Secondary));
    let live_source = secondary.or_else(|| {
        provider.windows.iter().find(|w| {
            matches!(w.lane, Lane::Primary) && w.rate.minutes.is_some_and(|m| m >= WEEK_MINUTES)
        })
    });
    let session = provider
        .windows
        .iter()
        .find(|w| matches!(w.lane, Lane::Primary));
    Inputs {
        id,
        email: provider.email.clone(),
        live: live_source.map(|w| core_window(&w.rate)),
        session: session.map(|w| core_window(&w.rate)),
        weekly: secondary.map(|w| core_window(&w.rate)),
    }
}

fn core_window(rate: &model::RateWindow) -> CoreRateWindow {
    CoreRateWindow::with_details(
        rate.used,
        rate.minutes.map(|m| m as u32),
        rate.resets_at,
        rate.reset.clone(),
    )
}

/// Blocking load; call from a worker thread only.
pub fn load(inputs: &Inputs) -> ChartData {
    let key = inputs.id.cli_name();
    let mut data = ChartData {
        loaded_at: Instant::now(),
        cost: Vec::new(),
        tokens: Vec::new(),
        tokens_incomplete: false,
        incomplete: 0,
        quota: Vec::new(),
        dashboard: None,
        burndown: burndown(inputs, Utc::now()),
    };
    let Some(snapshot) =
        build_chart_snapshot(key, inputs.email.as_deref(), inputs.live.as_ref(), None)
    else {
        return data;
    };
    data.quota = snapshot
        .quota_window_history
        .as_ref()
        .map(|history| {
            history
                .windows
                .iter()
                .map(|w| QuotaRow {
                    range: format!(
                        "{} – {}",
                        w.start.format("%Y-%m-%d %H:%M"),
                        w.end.format("%Y-%m-%d %H:%M")
                    ),
                    tokens: format_tokens(
                        w.total_tokens,
                        w.tokens_are_complete,
                        w.boundaries_are_estimated,
                    ),
                    cost: format_cost(
                        w.total_cost_usd,
                        w.cost_is_complete,
                        w.boundaries_are_estimated,
                    ),
                })
                .collect()
        })
        .unwrap_or_default();
    data.incomplete = last_n(snapshot.daily_incomplete, CHART_DAYS)
        .iter()
        .map(|(_, n)| n)
        .sum();
    data.cost = last_n(
        snapshot
            .daily_cost
            .into_iter()
            .map(|(day, cost)| (day, cost.unwrap_or(0.0)))
            .collect(),
        CHART_DAYS,
    );
    data.tokens = last_n(snapshot.daily_tokens, CHART_DAYS);
    data.tokens_incomplete = snapshot.tokens_incomplete;
    if matches!(key, "codex" | "openai") {
        data.dashboard = inputs.email.as_deref().and_then(load_dashboard);
    }
    data
}

/// Session series first (the shorter window), then weekly, as upstream does.
fn burndown(inputs: &Inputs, now: DateTime<Utc>) -> Option<QuotaBurndownModel> {
    if !matches!(inputs.id, ProviderId::Claude | ProviderId::Codex) {
        return None;
    }
    let histories = load_persisted_history(inputs.id.cli_name(), inputs.email.as_deref());
    let entries = |name: PlanUtilizationSeriesName| -> Vec<PlanUtilizationHistoryEntry> {
        histories
            .iter()
            .find(|h| h.name == name)
            .map(|h| h.entries.clone())
            .unwrap_or_default()
    };
    let tolerance = inputs.id.usage_decrease_tolerance_percent();
    let live = |name: PlanUtilizationSeriesName, window: &CoreRateWindow| {
        window.window_minutes?;
        QuotaBurndownModel::build_with_usage_decrease_tolerance(
            &entries(name),
            window,
            now,
            tolerance,
        )
    };
    inputs
        .session
        .as_ref()
        .and_then(|w| live(PlanUtilizationSeriesName::Session, w))
        .or_else(|| {
            inputs
                .weekly
                .as_ref()
                .and_then(|w| live(PlanUtilizationSeriesName::Weekly, w))
        })
}

fn load_dashboard(email: &str) -> Option<DashboardData> {
    let cache = OpenAIDashboardCacheStore::load()?;
    if !cache.account_email.eq_ignore_ascii_case(email) {
        return None;
    }
    let days = if cache.snapshot.daily_breakdown.is_empty() {
        &cache.snapshot.usage_breakdown
    } else {
        &cache.snapshot.daily_breakdown
    };
    let credits: Vec<(String, f64)> = days
        .iter()
        .map(|d| (d.day.clone(), d.total_credits_used))
        .collect();
    let usage: Vec<(String, Vec<(String, f64)>)> = days
        .iter()
        .map(|d| {
            let mut services: Vec<(String, f64)> = d
                .services
                .iter()
                .map(|s| (s.service.clone(), s.credits_used))
                .collect();
            services.sort_by(|a, b| a.0.cmp(&b.0));
            (d.day.clone(), services)
        })
        .collect();
    Some(DashboardData {
        credits: last_n(credits, CHART_DAYS),
        usage: last_n(usage, USAGE_DAYS),
    })
}
