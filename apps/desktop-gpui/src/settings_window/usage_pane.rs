//! Usage & Spend (tabs/UsageSpendTab.tsx): the header with Refresh, the
//! period picker, per-currency stat strips, the coverage line, the Providers
//! view, the daily ledger, the data controls with exports, and the Share
//! Stats dialog (see `share`). Sizes are the dark values measured over CDP
//! from the Tauri proof build.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Duration;

use codexbar::core::ProviderId;
use codexbar::cost_reporting_period::CostReportingPeriod;
use codexbar::currency::CURRENCIES;
use codexbar::locale::{LocaleKey as K, format_locale, get_text};
use codexbar::settings::normalize_spend_dashboard_hidden_source_ids;
use gpui::{
    AnyElement, ClipboardItem, Context, Div, FontWeight, Hsla, Role, SharedString, Toggled, Window,
    div, prelude::*, px, rgb, svg,
};
use serde_json::Value;

mod activity;
mod breakdown;
mod sessions;
mod share;
mod trend;

use super::SettingsView;
use crate::press::Press;
use crate::{KeyboardFocus, white};

/// `settings-section__caption`: rgba(235,235,245,.5).
fn caption_color_in(pal: crate::theme::Palette) -> Hsla {
    gpui::rgba((pal.soft << 8) | 0x80).into()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SpendView {
    #[default]
    Providers,
    Models,
    Projects,
    Sessions,
}

/// Silent reloads after provider or settings events wait this long, so a
/// burst of events scans once.
const RELOAD_COALESCE: Duration = Duration::from_millis(200);
/// SPEND_DASHBOARD_PERIODS.
const PERIODS: [&str; 5] = [
    "rolling:7",
    "rolling:30",
    "rolling:90",
    "month-to-date",
    "all",
];
const LEDGER_COLLAPSED_ROWS: usize = 30;

pub struct SpendState {
    pub summary: Option<Value>,
    pub loading: bool,
    pub error: Option<String>,
    pub notice: Option<Result<String, String>>,
    pub view: SpendView,
    pub controls_open: bool,
    pub ledger_all: bool,
    pub generation: u64,
    pub requested: bool,
    pub breakdown: breakdown::BreakdownState,
    pub sessions: sessions::SessionsState,
    #[allow(dead_code)]
    pub trend: trend::TrendState,
    #[allow(dead_code)]
    pub activity: activity::ActivityState,
    #[allow(dead_code)]
    pub share: share::ShareState,
    /// The visible summary, rebuilt when the summary or the hidden sources change.
    visible: RefCell<Option<(Vec<String>, Rc<Value>)>>,
}

impl Default for SpendState {
    fn default() -> Self {
        Self {
            summary: None,
            loading: false,
            error: None,
            notice: None,
            view: SpendView::Providers,
            controls_open: true,
            ledger_all: false,
            generation: 0,
            requested: false,
            breakdown: Default::default(),
            sessions: Default::default(),
            visible: RefCell::default(),
            trend: Default::default(),
            activity: Default::default(),
            share: Default::default(),
        }
    }
}

// ── Formatting (lib/usageSpendSharing.ts) ─────────────────────────────

fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `formatUsd`: currency symbol, thousands, two decimals; "—" when unknown.
pub fn format_money(amount: Option<f64>, currency: &str) -> String {
    let Some(amount) = amount.filter(|a| a.is_finite()) else {
        return "—".to_string();
    };
    let cents = (amount.abs() * 100.0).round() as u64;
    let symbol = if currency.eq_ignore_ascii_case("USD") {
        "$".to_string()
    } else {
        CURRENCIES
            .iter()
            .find(|c| c.code.eq_ignore_ascii_case(currency))
            .map(|c| c.symbol.to_string())
            .unwrap_or_else(|| format!("{currency} "))
    };
    let sign = if amount < 0.0 && cents > 0 { "-" } else { "" };
    format!(
        "{sign}{symbol}{}.{:02}",
        group_thousands(cents / 100),
        cents % 100
    )
}

/// `formatCompactTokens`: en-US compact, at most one fraction digit.
pub fn format_compact(n: Option<f64>) -> String {
    let Some(n) = n.filter(|n| n.is_finite()) else {
        return "—".to_string();
    };
    const UNITS: [(f64, &str); 4] = [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")];
    let abs = n.abs();
    for (i, (scale, unit)) in UNITS.iter().enumerate() {
        if abs >= *scale {
            let v = (abs / scale * 10.0).round() / 10.0;
            // 999.95K rounds to 1000K; Intl shows the next unit.
            if v >= 1000.0 && i > 0 {
                let (s2, u2) = UNITS[i - 1];
                return trim_point(n.signum() * (abs / s2 * 10.0).round() / 10.0, u2);
            }
            return trim_point(n.signum() * v, unit);
        }
    }
    trim_point(n.round(), "")
}

/// Marks a token figure that is only a floor from an incomplete scan (#5458).
fn mark_lower_bound(text: String, lower_bound: bool) -> String {
    if lower_bound {
        format!("≥{text}")
    } else {
        text
    }
}

/// `formatSpendMetric` (lib/usageSpendSharing.ts): complete cost, else a known
/// subtotal template, then tokens; both cost and tokens carry a floor sign when
/// the scan is a lower bound. Unknown values are left out; all unknown is "—".
pub(super) fn format_spend_metric(
    cost: Option<f64>,
    tokens: Option<f64>,
    currency: &str,
    token_label: &str,
    known_subtotal: Option<f64>,
    known_subtotal_template: &str,
    lower_bound: bool,
) -> String {
    let mut parts = Vec::new();
    if let Some(cost) = cost.filter(|c| c.is_finite()) {
        parts.push(mark_lower_bound(
            format_money(Some(cost), currency),
            lower_bound,
        ));
    } else if let Some(subtotal) = known_subtotal.filter(|s| s.is_finite()) {
        parts.push(known_subtotal_template.replace("{}", &format_money(Some(subtotal), currency)));
    }
    if let Some(tokens) = tokens.filter(|t| t.is_finite()) {
        parts.push(mark_lower_bound(
            format!(
                "{} {token_label}",
                group_thousands(tokens.max(0.0).round() as u64)
            ),
            lower_bound,
        ));
    }
    if parts.is_empty() {
        "—".to_string()
    } else {
        parts.join(" · ")
    }
}

fn trim_point(v: f64, unit: &str) -> String {
    let s = format!("{v:.1}");
    let s = s.strip_suffix(".0").unwrap_or(&s);
    format!("{s}{unit}")
}

fn num(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(Value::as_f64)
}

fn string<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn array<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn value_flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool) == Some(true)
}

fn estimate_subtotal(row: &Value, key: &str) -> Option<f64> {
    row.get(key)
        .and_then(|estimate| num(estimate, "knownSubtotalUsd"))
}

fn row_period_cost(row: &Value) -> Option<f64> {
    num(row, "periodCost").or_else(|| estimate_subtotal(row, "periodEstimate"))
}

/// `visibleUsageSpendSummary`: hidden sources drop out of rows, the
/// contract and the trend.
fn visible_summary(summary: &Value, hidden: &[String]) -> Value {
    let is_hidden = |id: &str| hidden.iter().any(|h| h.eq_ignore_ascii_case(id));
    let mut out = summary.clone();
    if let Some(rows) = out.get_mut("rows").and_then(Value::as_array_mut) {
        rows.retain(|r| !is_hidden(string(r, "providerId")));
    }
    let contract_id = summary
        .get("contract")
        .map(|c| string(c, "providerId").to_string())
        .unwrap_or_default();
    if is_hidden(&contract_id)
        && let Some(c) = out.get_mut("contract").and_then(Value::as_object_mut)
    {
        for key in [
            "models",
            "projects",
            "conversations",
            "daily",
            "hourlyActivity",
        ] {
            if let Some(slot) = c.get_mut(key) {
                *slot = Value::Array(Vec::new());
            }
        }
    }
    if let Some(groups) = out.get_mut("modelGroups").and_then(Value::as_array_mut) {
        groups.retain(|g| !is_hidden(string(g, "providerId")));
    }
    out
}

struct CurrencyTotal {
    currency: String,
    cost: Option<f64>,
    cost_lower_bound: bool,
    tokens: Option<f64>,
    tokens_lower_bound: bool,
    sources: usize,
}

/// `spendTotalsByCurrency`: USD first, then by code.
fn totals_by_currency(rows: &[Value]) -> Vec<CurrencyTotal> {
    let mut by: BTreeMap<String, CurrencyTotal> = BTreeMap::new();
    for row in rows {
        let mut currency = string(row, "currency").to_ascii_uppercase();
        if currency.is_empty() {
            currency = "USD".to_string();
        }
        let entry = by.entry(currency.clone()).or_insert(CurrencyTotal {
            currency,
            cost: None,
            cost_lower_bound: false,
            tokens: None,
            tokens_lower_bound: false,
            sources: 0,
        });
        let complete_cost = num(row, "periodCost");
        let cost = complete_cost.or_else(|| estimate_subtotal(row, "periodEstimate"));
        if let Some(c) = cost {
            entry.cost = Some(entry.cost.unwrap_or(0.0) + c);
        }
        if value_flag(row, "periodCostIsPartial") {
            entry.cost_lower_bound = true;
        }
        if complete_cost.is_some() && value_flag(row, "periodTokensLowerBound") {
            entry.cost_lower_bound = true;
        }
        if let Some(t) = num(row, "periodTokens") {
            entry.tokens = Some(entry.tokens.unwrap_or(0.0) + t);
            entry.tokens_lower_bound |= value_flag(row, "periodTokensLowerBound");
        }
        entry.sources += 1;
    }
    let mut out: Vec<CurrencyTotal> = by.into_values().collect();
    out.sort_by_key(|t| (t.currency != "USD", t.currency.clone()));
    out
}

impl SettingsView {
    fn period_label(&self, p: CostReportingPeriod, short: bool) -> SharedString {
        let lang = self.lang();
        match p {
            CostReportingPeriod::MonthToDate => get_text(lang, K::CostPeriodMonthToDate),
            CostReportingPeriod::AllAvailable if short => get_text(lang, K::CostPeriodShortAll),
            CostReportingPeriod::AllAvailable => get_text(lang, K::CostPeriodAll),
            CostReportingPeriod::Rolling(n) if short => {
                format_locale(lang, K::CostPeriodShortDays, &[&n.to_string()])
            }
            CostReportingPeriod::Rolling(1) => get_text(lang, K::CostPeriodToday),
            CostReportingPeriod::Rolling(n) => {
                format_locale(lang, K::CostPeriodLastDays, &[&n.to_string()])
            }
        }
        .into()
    }

    fn tracking(&self) -> bool {
        self.settings.cost_usage_enabled
            && self
                .spend
                .summary
                .as_ref()
                .and_then(|s| s.get("costTrackingEnabled"))
                .and_then(Value::as_bool)
                != Some(false)
    }

    /// Called from render: the pane loads when it opens.
    pub(super) fn ensure_spend(&mut self, cx: &mut Context<Self>) {
        if self.nav.pane == super::Pane::UsageSpend && !self.spend.requested {
            self.load_spend(false, cx);
        }
    }

    /// Scan off the UI thread. A newer load or reload drops older results.
    pub(super) fn load_spend(&mut self, force: bool, cx: &mut Context<Self>) {
        self.spend.requested = true;
        self.spend.generation += 1;
        let generation = self.spend.generation;
        if force || self.spend.summary.is_none() {
            self.spend.loading = true;
        }
        let providers = crate::store(cx).read(cx).providers.clone();
        let period = self.settings.spend_dashboard_period.raw();
        let task = cx.background_executor().spawn(async move {
            if let Some(text) = crate::read_env_file("CODEXBAR_SEED_USAGE_SPEND_JSON") {
                return serde_json::from_str::<Value>(&text).map_err(|e| e.to_string());
            }
            serde_json::to_value(crate::usage_spend::summary(
                &providers,
                Some(&period),
                force,
            ))
            .map_err(|e| e.to_string())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.spend.generation != generation {
                    return;
                }
                this.spend.loading = false;
                match result {
                    Ok(v) => {
                        this.spend.summary = Some(v);
                        this.spend.visible.replace(None);
                        this.spend.error = None;
                        this.sync_session_detail(cx);
                    }
                    Err(e) => this.spend.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Provider-updated and settings-changed: one silent reload per burst.
    pub(super) fn schedule_spend_reload(&mut self, cx: &mut Context<Self>) {
        if self.nav.pane != super::Pane::UsageSpend || !self.spend.requested {
            return;
        }
        self.spend.generation += 1;
        let generation = self.spend.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RELOAD_COALESCE).await;
            this.update(cx, |this, cx| {
                if this.spend.generation == generation {
                    this.load_spend(false, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn update_spend(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut codexbar::settings::Settings),
    ) {
        self.update(cx, change);
        self.load_spend(false, cx);
    }

    fn visible(&self) -> Option<Rc<Value>> {
        let summary = self.spend.summary.as_ref()?;
        let hidden = &self.settings.spend_dashboard_hidden_source_ids;
        let mut cache = self.spend.visible.borrow_mut();
        if let Some((_, visible)) = cache.as_ref().filter(|(cached, _)| cached == hidden) {
            return Some(visible.clone());
        }
        let visible = Rc::new(visible_summary(summary, hidden));
        *cache = Some((hidden.clone(), visible.clone()));
        Some(visible)
    }

    /// Copy and Export payload: the visible summary without tokenActivity.
    fn export_payload(&self) -> Option<String> {
        let mut v = self.visible()?.as_ref().clone();
        if let Some(o) = v.as_object_mut() {
            o.remove("tokenActivity");
        }
        serde_json::to_string_pretty(&v).ok()
    }

    fn export_spend(&mut self, cx: &mut Context<Self>) {
        let Some(payload) = self.export_payload() else {
            return;
        };
        let day = self
            .spend
            .summary
            .as_ref()
            .map(|s| string(s, "reportingDay").to_string())
            .unwrap_or_default();
        let dir = std::env::var_os("USERPROFILE")
            .map(|h| std::path::PathBuf::from(h).join("Documents"))
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some(&format!("codexbar-usage-spend-{day}.json")));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let result = crate::usage_spend::write_export(&path, &payload)
                .map(|_| path.display().to_string());
            this.update(cx, |this, cx| {
                this.spend.notice = Some(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ── Pane ──────────────────────────────────────────────────────────
    pub(super) fn usage_spend(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let lang = self.lang();
        let t = |k| -> SharedString { get_text(lang, k).into() };
        let tracking = self.tracking();
        let mut pane = div()
            .flex()
            .flex_col()
            .child(self.spend_header(tracking, cx));
        if self.settings.cost_usage_enabled {
            pane = pane.child(self.period_picker(cx));
        }
        if let Some(e) = &self.spend.error {
            pane = pane.child(
                div()
                    .mt(px(8.0))
                    .text_size(px(12.0))
                    .text_color(rgb(pal.error_row))
                    .child(format!("{}: {e}", t(K::UsageSpendRefreshFailures))),
            );
        }
        if !tracking {
            pane = pane.child(
                Self::group_in(
                    pal,
                    None,
                    vec![
                        div()
                            .py(px(10.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight(650.0))
                                    .child(t(K::UsageSpendTrackingOffTitle)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .line_height(px(16.8))
                                    .text_color(rgb(pal.text_2))
                                    .child(t(K::UsageSpendTrackingOffBody)),
                            )
                            .into_any_element(),
                    ],
                    None,
                )
                .mt(px(16.0)),
            );
        } else if let Some(summary) = self.visible() {
            pane = pane.child(self.spend_body(&summary, window, cx));
        } else if self.spend.loading {
            pane = pane.child(Self::caption_in(pal, t(K::UsageSpendLoading)).mt(px(20.0)));
        }
        pane.child(self.spend_controls(tracking, cx))
    }

    fn caption(text: impl Into<SharedString>) -> Div {
        Self::caption_in(crate::theme::current(), text)
    }

    fn caption_in(pal: crate::theme::Palette, text: impl Into<SharedString>) -> Div {
        div()
            .text_size(px(11.0))
            .line_height(px(15.4))
            .text_color(caption_color_in(pal))
            .child(text.into())
    }

    fn spend_header(&self, tracking: bool, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let lang = self.lang();
        let enabled = tracking && !self.spend.loading;
        let label: SharedString = if self.spend.loading {
            get_text(lang, K::UsageSpendLoading).into()
        } else {
            get_text(lang, K::UsageSpendRefresh).into()
        };
        let refresh = Self::button_in(pal, "spend-refresh", label, false)
            .gap(px(4.0))
            .when(!self.spend.loading, |b| {
                b.child(
                    svg()
                        .path("icons/reset.svg")
                        .size(px(12.0))
                        .text_color(rgb(pal.text_2)),
                )
                .flex_row_reverse()
            })
            .when(!enabled, |b| b.opacity(0.5))
            .when(enabled, |b| {
                b.on_press(cx.listener(|this, _, _, cx| this.load_spend(true, cx)))
            });
        div()
            .flex()
            .items_start()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(16.0))
                            .mb(px(8.0))
                            .flex()
                            .items_center()
                            .text_size(px(13.0))
                            .font_weight(FontWeight(600.0))
                            .child(get_text(lang, K::UsageSpendTitle)),
                    )
                    .child(Self::caption_in(pal, get_text(lang, K::UsageSpendCaption))),
            )
            .child(refresh)
    }

    fn period_picker(&self, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let current = self.settings.spend_dashboard_period;
        let mut options: Vec<CostReportingPeriod> = PERIODS
            .iter()
            .filter_map(|p| CostReportingPeriod::parse(p))
            .collect();
        if !options.contains(&current) {
            options.push(current);
        }
        let mut row = div()
            .mt(px(16.0))
            .h(px(30.0))
            .p(px(2.0))
            .gap(px(2.0))
            .flex()
            .bg(pal.tint(0.03))
            .border_1()
            .border_color(pal.tint(0.06))
            .rounded(px(8.0));
        for (i, p) in options.into_iter().enumerate() {
            let active = p == current;
            let label = self.period_label(p, p != CostReportingPeriod::MonthToDate);
            row = row.child(
                div()
                    .id(("spend-period", i))
                    .focus_ring(pal.accent)
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_size(px(13.0))
                    .text_color(if active {
                        rgb(pal.text).into()
                    } else {
                        caption_color_in(pal)
                    })
                    .when(active, |d| d.bg(pal.tint(0.06)))
                    .when(!active, |d| d.hover(|s| s.text_color(rgb(pal.text))))
                    .child(label)
                    .on_press(cx.listener(move |this, _, _, cx| {
                        if this.settings.spend_dashboard_period != p {
                            this.update_spend(cx, |s| s.spend_dashboard_period = p);
                        }
                    })),
            );
        }
        row
    }

    fn spend_body(&self, summary: &Rc<Value>, window: &Window, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let lang = self.lang();
        let t = |k| -> SharedString { get_text(lang, k).into() };
        let rows = array(summary, "rows");
        let null = Value::Null;
        let contract = summary.get("contract").unwrap_or(&null);
        let mut body = div().flex().flex_col();
        if rows.is_empty() {
            body = body.child(Self::caption_in(pal, t(K::UsageSpendEmpty)).mt(px(20.0)));
        }
        for total in totals_by_currency(rows) {
            body = body.child(
                div()
                    .mt(px(20.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(16.0))
                            .flex()
                            .items_center()
                            .text_size(px(13.0))
                            .font_weight(FontWeight(650.0))
                            .child(total.currency.clone()),
                    )
                    .child(Self::caption_in(pal, t(K::UsageSpendLocalHistory)))
                    .child(
                        div()
                            .mt(px(8.0))
                            .pb(px(16.0))
                            .border_b_1()
                            .border_color(pal.tint(0.08))
                            .flex()
                            .gap(px(12.0))
                            .child(Self::stat(
                                pal,
                                t(K::UsageSpendEstimatedSpend),
                                mark_lower_bound(
                                    format_money(total.cost, &total.currency),
                                    total.cost.is_some() && total.cost_lower_bound,
                                ),
                            ))
                            .child(Self::stat(
                                pal,
                                t(K::UsageSpendTrackedTokens),
                                mark_lower_bound(
                                    format_compact(total.tokens),
                                    total.tokens_lower_bound,
                                ),
                            ))
                            .child(Self::stat(
                                pal,
                                t(K::UsageSpendSources),
                                total.sources.to_string(),
                            )),
                    ),
            );
        }
        if !array(summary, "tokenActivity").is_empty() {
            body = body.child(self.token_activity(summary, cx));
        }
        if let Some(mix) = self.token_mix(contract) {
            body = body.child(mix);
        }
        if let Some(line) = self.coverage_line(contract) {
            body = body.child(Self::caption_in(pal, line).mt(px(16.0)));
        }
        body = body.child(self.spend_card(summary, contract, window, cx));
        if !array(contract, "daily").is_empty() {
            body = body.child(self.trend_panel(contract, cx));
        }
        body.child(self.ledger(array(contract, "daily"), cx))
    }

    fn stat(pal: crate::theme::Palette, label: SharedString, value: String) -> Div {
        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(15.0))
                    .text_size(px(12.0))
                    .text_color(rgb(pal.text_2))
                    .child(label),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .h(px(23.0))
                    .flex()
                    .items_center()
                    .text_size(px(20.0))
                    .font_weight(FontWeight(650.0))
                    .child(value),
            )
    }

    /// CoverageLine: hidden when nothing was counted and provenance is unknown.
    fn coverage_line(&self, contract: &Value) -> Option<String> {
        let lang = self.lang();
        let cov = contract.get("priceCoverage")?;
        let n = |k| num(cov, k).unwrap_or(0.0) as u64;
        let counted = n("priced") + n("unpriced") + n("unmetered") + n("estimated");
        let provenance = string(contract, "provenance");
        if counted == 0 && provenance == "unknown" {
            return None;
        }
        let prov = match provenance {
            "listPriceEstimate" => K::UsageSpendApiEstimate,
            "vendorMetered" => K::UsageSpendVendorMetered,
            "mixed" => K::UsageSpendMixedSources,
            _ => K::UsageSpendUnknown,
        };
        let mut parts = vec![
            format!("{} {}", get_text(lang, K::UsageSpendPriced), n("priced")),
            format!(
                "{} {}",
                get_text(lang, K::UsageSpendUnpricedCount),
                n("unpriced")
            ),
            format!(
                "{} {}",
                get_text(lang, K::UsageSpendUnmetered),
                n("unmetered")
            ),
            format!(
                "{} {}",
                get_text(lang, K::UsageSpendEstimated),
                n("estimated")
            ),
            get_text(lang, prov),
        ];
        if contract.get("customPricingActive").and_then(Value::as_bool) == Some(true) {
            parts.push(get_text(lang, K::UsageSpendCustomPricingActive));
        }
        Some(parts.join(" · "))
    }

    fn spend_card(
        &self,
        summary: &Rc<Value>,
        contract: &Value,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let pal = self.pal;
        let lang = self.lang();
        let t = |k| -> SharedString { get_text(lang, k).into() };
        let has_models = !array(summary, "modelGroups").is_empty();
        let mut views = vec![(SpendView::Providers, t(K::UsageSpendViewProviders))];
        if has_models {
            views.push((SpendView::Models, t(K::UsageSpendModels)));
        }
        views.push((SpendView::Projects, t(K::UsageSpendProjects)));
        views.push((SpendView::Sessions, t(K::UsageSpendViewSessions)));
        // The Models view disappears with its groups; show Providers then.
        let active_view = if self.spend.view == SpendView::Models && !has_models {
            SpendView::Providers
        } else {
            self.spend.view
        };
        let mut tabs = div()
            .h(px(30.0))
            .mb(px(12.0))
            .p(px(2.0))
            .gap(px(2.0))
            .flex()
            .bg(pal.tint(0.03))
            .border_1()
            .border_color(pal.tint(0.06))
            .rounded(px(8.0));
        for (i, (view, label)) in views.into_iter().enumerate() {
            let active = active_view == view;
            tabs = tabs.child(
                div()
                    .id(("spend-view", i))
                    .focus_ring(pal.accent)
                    .role(Role::Tab)
                    .aria_label(label.clone())
                    .aria_selected(active)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .text_size(px(13.0))
                    .text_color(if active {
                        rgb(pal.text).into()
                    } else {
                        caption_color_in(pal)
                    })
                    .when(active, |d| d.bg(pal.tint(0.06)))
                    .child(label)
                    .on_press(cx.listener(move |this, _, _, cx| {
                        this.spend.view = view;
                        cx.notify();
                    })),
            );
        }
        let content = match active_view {
            SpendView::Providers => self.provider_groups(summary, contract, cx),
            SpendView::Models => self.models_view(summary, cx),
            SpendView::Projects => self.projects_view(contract, cx),
            SpendView::Sessions => self.sessions_view(summary, window, cx),
        };
        div()
            .mt(px(28.0))
            .p(px(12.0))
            .bg(pal.tint(0.05))
            .border_1()
            .border_color(pal.tint(0.08))
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .child(tabs)
            .child(content)
    }

    /// `buildSpendProviderRowGroups`: one group per row, by cost, then
    /// tokens, then name.
    fn provider_groups(&self, summary: &Value, contract: &Value, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let lang = self.lang();
        let tokens_word = get_text(lang, K::UsageSpendTokens);
        let mut rows: Vec<&Value> = array(summary, "rows").iter().collect();
        rows.sort_by(|a, b| {
            let key = |r: &Value| {
                (
                    row_period_cost(r).unwrap_or(-1.0),
                    num(r, "periodTokens").unwrap_or(-1.0),
                )
            };
            let (ac, at) = key(a);
            let (bc, bt) = key(b);
            bc.total_cmp(&ac)
                .then(bt.total_cmp(&at))
                .then_with(|| string(a, "displayName").cmp(string(b, "displayName")))
        });
        let caption = format_locale(
            lang,
            K::UsageSpendModelsPeriodCaption,
            &[self
                .period_label(self.settings.spend_dashboard_period, false)
                .as_ref()],
        );
        let mut list = div().mt(px(22.0)).flex().flex_col().gap(px(6.0));
        for row in rows {
            let id = string(row, "providerId");
            let currency = match string(row, "currency") {
                "" => "USD",
                c => c,
            };
            let is_contract = id == string(contract, "providerId");
            let has_models = is_contract && !array(contract, "models").is_empty();
            let unpriced = contract
                .get("priceCoverage")
                .and_then(|c| num(c, "unpriced"))
                .unwrap_or(0.0);
            let cost_partial = is_contract && unpriced > 0.0;
            let lower_bound = |key: &str| row.get(key).and_then(Value::as_bool) == Some(true);
            let mut parts = Vec::new();
            if let Some(cost) = num(row, "periodCost") {
                let prefix = if lower_bound("periodTokensLowerBound") {
                    "≥"
                } else if cost_partial {
                    "~"
                } else {
                    ""
                };
                parts.push(format!("{prefix}{}", format_money(Some(cost), currency)));
            } else if let Some(subtotal) = estimate_subtotal(row, "periodEstimate") {
                parts.push(format!("≥{}", format_money(Some(subtotal), currency)));
            }
            if let Some(n) = num(row, "periodTokens") {
                let period_lower_bound = lower_bound("periodTokensLowerBound");
                parts.push(mark_lower_bound(
                    format!(
                        "{} {tokens_word}",
                        group_thousands(n.max(0.0).round() as u64)
                    ),
                    period_lower_bound,
                ));
            }
            let metric = if parts.is_empty() {
                "—".to_string()
            } else {
                parts.join(" · ")
            };
            let known_template = get_text(lang, K::UsageSpendKnownSubtotal);
            let seven_day = format_spend_metric(
                num(row, "sevenDay"),
                num(row, "sevenDayTokens"),
                currency,
                &tokens_word,
                estimate_subtotal(row, "sevenDayEstimate"),
                &known_template,
                lower_bound("sevenDayTokensLowerBound"),
            );
            let thirty_day = format_spend_metric(
                num(row, "thirtyDay"),
                num(row, "thirtyDayTokens"),
                currency,
                &tokens_word,
                estimate_subtotal(row, "thirtyDayEstimate"),
                &known_template,
                lower_bound("thirtyDayTokensLowerBound"),
            );
            let mut detail = format!(
                "{}: {} · {}: {} · {}",
                get_text(lang, K::UsageSpendCol7d),
                seven_day,
                get_text(lang, K::UsageSpendCol30d),
                thirty_day,
                string(row, "source"),
            );
            if row.get("refreshing").and_then(Value::as_bool) == Some(true) {
                detail.push_str(" · ");
                detail.push_str(&get_text(lang, K::UsageSpendRefreshing));
            }
            let (icon_path, letter) = crate::provider_icons::icon(id);
            let make_icon = |mono: bool| -> AnyElement {
                match icon_path {
                    Some(path) => svg()
                        .path(path)
                        .flex_none()
                        .size(px(20.0))
                        .text_color(pal.tint(if mono { 0.7 } else { 0.85 }))
                        .into_any_element(),
                    None => div()
                        .flex_none()
                        .size(px(20.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(11.0))
                        .child(letter.to_string())
                        .into_any_element(),
                }
            };
            let collapsed = self.spend.breakdown.collapsed.contains(id);
            let key = id.to_string();
            list = list.child(
                div()
                    .flex_none()
                    .px(px(12.0))
                    .py(px(5.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id(SharedString::from(format!("spend-group-{id}")))
                            .focus_ring(crate::theme::current().accent)
                            .role(Role::Button)
                            .aria_label(string(row, "displayName").to_string())
                            .aria_expanded(has_models && !collapsed)
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(13.33))
                            .cursor_pointer()
                            .child(make_icon(false))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(string(row, "displayName").to_string()),
                            )
                            .child(div().flex_none().child(metric))
                            .when(has_models, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .ml(px(4.0))
                                        .text_size(px(10.0))
                                        .child(if collapsed { "▸" } else { "▾" }),
                                )
                            })
                            .on_press(cx.listener(move |this, _, _, cx| {
                                breakdown::flip(&mut this.spend.breakdown.collapsed, &key);
                                cx.notify();
                            })),
                    )
                    .child(Self::caption_in(pal, detail).mt(px(4.0)))
                    .when(has_models && !collapsed, |d| {
                        d.child(self.provider_models(id, contract, || make_icon(true), cx))
                    }),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(Self::caption_in(pal, caption))
            .child(list)
    }

    fn ledger(&self, daily: &[Value], cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let lang = self.lang();
        let t = |k| -> SharedString { get_text(lang, k).into() };
        let mut points: Vec<&Value> = daily.iter().collect();
        points.sort_by(|a, b| string(b, "day").cmp(string(a, "day")));
        if !self.spend.ledger_all {
            points.truncate(LEDGER_COLLAPSED_ROWS);
        }
        let mut section = div()
            .mt(px(21.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(16.5))
                    .line_height(px(22.0))
                    .font_weight(FontWeight::BOLD)
                    .child(t(K::UsageSpendDailyLedger)),
            )
            .child(Self::caption_in(pal, t(K::UsageSpendDailyLedgerHelper)).mt(px(2.0)));
        if points.is_empty() {
            return section.child(Self::caption_in(pal, t(K::UsageSpendNoDailyData)).mt(px(16.0)));
        }
        let cell = |s: SharedString, head: bool| {
            div()
                .flex_1()
                .py(px(4.0))
                .text_size(px(12.0))
                .when(head, |d| {
                    d.text_color(rgb(pal.text_2)).font_weight(FontWeight(600.0))
                })
                .child(s)
        };
        let mut table = div().mt(px(12.0)).flex().flex_col().child(
            div()
                .flex()
                .border_b_1()
                .border_color(pal.tint(0.08))
                .child(cell(t(K::UsageSpendColDate), true))
                .child(cell(t(K::UsageSpendColCost), true))
                .child(cell(t(K::UsageSpendColTokens), true)),
        );
        for p in points {
            let cost = match num(p, "costUsd") {
                Some(c) => format_money(Some(c), "USD"),
                None => get_text(lang, K::UsageSpendUnknown),
            };
            let tokens = match num(p, "totalTokens") {
                Some(n) => format!(
                    "{} {}",
                    group_thousands(n.max(0.0) as u64),
                    get_text(lang, K::UsageSpendTokens)
                ),
                None => get_text(lang, K::UsageSpendUnknown),
            };
            table = table.child(
                div()
                    .flex()
                    .child(cell(string(p, "day").to_string().into(), false))
                    .child(cell(cost.into(), false))
                    .child(cell(tokens.into(), false)),
            );
        }
        section = section.child(table);
        if daily.len() > LEDGER_COLLAPSED_ROWS {
            let label: SharedString = if self.spend.ledger_all {
                t(K::UsageSpendShowLess)
            } else {
                format!("{} ({})", t(K::UsageSpendShowAll), daily.len()).into()
            };
            section = section.child(div().mt(px(8.0)).flex().child(
                Self::button_in(pal, "spend-ledger-all", label, false).on_press(cx.listener(
                    |this, _, _, cx| {
                        this.spend.ledger_all = !this.spend.ledger_all;
                        cx.notify();
                    },
                )),
            ));
        }
        section
    }

    fn checkbox(pal: crate::theme::Palette, id: SharedString, on: bool) -> Div {
        let _ = id;
        div()
            .flex_none()
            .size(px(16.0))
            .rounded(px(3.0))
            .flex()
            .items_center()
            .justify_center()
            .when(on, |d| {
                d.bg(rgb(pal.accent)).child(
                    svg()
                        .path("icons/check.svg")
                        .size(px(12.0))
                        .text_color(rgb(pal.ink)),
                )
            })
            .when(!on, |d| d.border_1().border_color(pal.tint(0.35)))
    }

    fn spend_controls(&self, tracking: bool, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let lang = self.lang();
        let t = |k| -> SharedString { get_text(lang, k).into() };
        let s = &self.settings;
        let open = self.spend.controls_open;
        let summary_row = div()
            .id("spend-controls-summary")
            .focus_ring(pal.accent)
            .role(Role::Button)
            .aria_label(t(K::UsageSpendDataControls))
            .aria_expanded(open)
            .mt(px(30.0))
            .mb(px(8.0))
            .h(px(16.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(13.0))
            .font_weight(FontWeight(650.0))
            .child(if open { "▼" } else { "▶" })
            .child(t(K::UsageSpendDataControls))
            .on_press(cx.listener(|this, _, _, cx| {
                this.spend.controls_open = !this.spend.controls_open;
                cx.notify();
            }));
        let mut section = div().flex().flex_col().child(summary_row);
        if !open {
            return section;
        }
        let mut fields = vec![Self::field_in(
            pal,
            t(K::UsageSpendTrackCosts),
            Some(t(K::UsageSpendTrackCostsHelper)),
            self.toggle(
                "spend-track-costs",
                t(K::UsageSpendTrackCosts),
                s.cost_usage_enabled,
                |this, on, cx| this.update_spend(cx, |s| s.cost_usage_enabled = on),
                cx,
            ),
        )];
        if tracking {
            fields.push(Self::field_in(
                pal,
                t(K::UsageSpendOpenCodexImport),
                None,
                self.toggle(
                    "spend-opencodex",
                    t(K::UsageSpendOpenCodexImport),
                    s.open_codex_usage_logs_enabled,
                    |this, on, cx| this.update_spend(cx, |s| s.open_codex_usage_logs_enabled = on),
                    cx,
                ),
            ));
            if s.open_codex_usage_logs_enabled {
                fields.push(Self::field_in(
                    pal,
                    t(K::UsageSpendHideNativeCodex),
                    None,
                    self.toggle(
                        "spend-hide-native",
                        t(K::UsageSpendHideNativeCodex),
                        s.hide_native_codex_cost_when_open_codex_present,
                        |this, on, cx| {
                            this.update_spend(cx, |s| {
                                s.hide_native_codex_cost_when_open_codex_present = on
                            })
                        },
                        cx,
                    ),
                ));
            }
            fields.push(self.sources_fieldset(cx));
        }
        let has_payload = !self.spend.loading && self.spend.summary.is_some();
        let copy = Self::button_in(pal, "spend-copy", t(K::UsageSpendCopyJson), false)
            .when(!has_payload, |b| b.opacity(0.5))
            .when(has_payload, |b| {
                b.on_press(cx.listener(|this, _, _, cx| {
                    if let Some(p) = this.export_payload() {
                        cx.write_to_clipboard(ClipboardItem::new_string(p));
                    }
                }))
            });
        let save = Self::button_in(pal, "spend-save", t(K::UsageSpendSaveJson), false)
            .when(!has_payload, |b| b.opacity(0.5))
            .when(has_payload, |b| {
                b.on_press(cx.listener(|this, _, _, cx| this.export_spend(cx)))
            });
        let share = Self::button_in(pal, "spend-share", t(K::UsageSpendShare), false)
            .on_press(cx.listener(|this, _, _, cx| this.share_stats(cx)));
        fields.push(
            div()
                .py(px(10.0))
                .flex()
                .gap(px(8.0))
                .child(copy)
                .child(save)
                .child(div().flex_1())
                .child(share)
                .into_any_element(),
        );
        let footer = self.spend.notice.as_ref().map(|n| {
            let (text, color): (String, Hsla) = match n {
                Ok(path) => (path.clone(), rgb(pal.text_2).into()),
                Err(e) => (e.clone(), rgb(pal.error_row).into()),
            };
            div().text_color(color).child(text).into_any_element()
        });
        section = section.child(Self::group_in(pal, None, fields, footer));
        section
    }

    /// `spendSources`: every row plus hidden ids, by display name.
    fn sources_fieldset(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = self.pal;
        let lang = self.lang();
        let hidden = &self.settings.spend_dashboard_hidden_source_ids;
        let mut sources: Vec<(String, String)> = Vec::new();
        if let Some(summary) = &self.spend.summary {
            for row in array(summary, "rows") {
                sources.push((
                    string(row, "providerId").to_ascii_lowercase(),
                    string(row, "displayName").to_string(),
                ));
            }
        }
        for id in hidden {
            if !sources.iter().any(|(s, _)| s == id) {
                let name = ProviderId::from_cli_name(id)
                    .map(|p| p.display_name().to_string())
                    .unwrap_or_else(|| id.clone());
                sources.push((id.clone(), name));
            }
        }
        sources.sort_by(|a, b| a.1.cmp(&b.1));
        let mut set = div().py(px(10.0)).flex().flex_col().gap(px(6.0)).child(
            div()
                .mb(px(4.0))
                .text_size(px(13.0))
                .line_height(px(18.2))
                .child(get_text(lang, K::UsageSpendSources)),
        );
        for (i, (id, name)) in sources.into_iter().enumerate() {
            let shown = !hidden.contains(&id);
            set = set.child(
                div()
                    .id(("spend-source", i))
                    .focus_ring(crate::theme::current().accent)
                    .role(Role::CheckBox)
                    .aria_label(name.clone())
                    .aria_toggled(if shown { Toggled::True } else { Toggled::False })
                    .h(px(16.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(13.0))
                    .child(Self::checkbox(pal, id.clone().into(), shown))
                    .child(name)
                    .on_press(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        this.update_spend(cx, |s| {
                            let mut ids = s.spend_dashboard_hidden_source_ids.clone();
                            if let Some(at) = ids.iter().position(|h| *h == id) {
                                ids.remove(at);
                            } else {
                                ids.push(id);
                            }
                            s.spend_dashboard_hidden_source_ids =
                                normalize_spend_dashboard_hidden_source_ids(ids);
                        });
                    })),
            );
        }
        set.into_any_element()
    }
}

// Dark-palette entry points for callers outside this file's owner set.
fn caption_color() -> Hsla {
    caption_color_in(crate::theme::current())
}

#[cfg(test)]
impl SettingsView {
    /// Test seam: shows a synthetic Usage & Spend summary, so no test reads the real usage logs.
    /// Call it after `navigate`, which clears `requested` and would otherwise start a load.
    pub(crate) fn set_spend_summary_for_test(&mut self, summary: Value, cx: &mut Context<Self>) {
        self.settings.cost_usage_enabled = true;
        self.settings.spend_activity_view_mode = "daily".to_string();
        self.spend.requested = true;
        self.spend.generation += 1;
        self.spend.loading = false;
        self.spend.error = None;
        self.spend.summary = Some(summary);
        self.spend.visible.replace(None);
        self.sync_session_detail(cx);
        cx.notify();
    }

    pub(crate) fn text_for_test(&self, key: codexbar::locale::LocaleKey) -> gpui::SharedString {
        self.t(key)
    }

    pub(crate) fn spend_keyboard_for_test(&self) -> Option<usize> {
        self.spend.activity.keyboard_for_test()
    }

    pub(crate) fn spend_pinned_for_test(&self) -> Option<i64> {
        self.spend.trend.pinned_key
    }

    pub(crate) fn spend_focused_interval_for_test(&self) -> Option<(i64, i64)> {
        self.spend.trend.focused_interval
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_lower_bound_marks_only_flagged_tokens() {
        assert_eq!(
            mark_lower_bound("1.2M tokens".to_string(), true),
            "≥1.2M tokens"
        );
        assert_eq!(
            mark_lower_bound("1.2M tokens".to_string(), false),
            "1.2M tokens"
        );
    }

    #[test]
    fn money_matches_intl() {
        assert_eq!(format_money(Some(126.3), "USD"), "$126.30");
        assert_eq!(format_money(Some(1234567.891), "USD"), "$1,234,567.89");
        assert_eq!(format_money(None, "USD"), "—");
    }

    #[test]
    fn compact_matches_intl() {
        assert_eq!(format_compact(Some(21_030_000.0)), "21M");
        assert_eq!(format_compact(Some(2_884_000.0)), "2.9M");
        assert_eq!(format_compact(Some(999_960.0)), "1M");
        assert_eq!(format_compact(Some(512.0)), "512");
        assert_eq!(format_compact(None), "—");
    }

    #[test]
    fn hidden_sources_drop_rows() {
        let s = serde_json::json!({"rows": [{"providerId": "codex"}, {"providerId": "claude"}],
            "contract": {"providerId": "all", "daily": [{"day": "2026-12-01"}]}});
        let v = visible_summary(&s, &["codex".to_string()]);
        assert_eq!(array(&v, "rows").len(), 1);
        assert_eq!(array(&v["contract"], "daily").len(), 1);
    }

    #[test]
    fn cost_lower_bound_follows_partial_scan_rows() {
        let flagged = totals_by_currency(&[serde_json::json!({
            "currency": "USD",
            "periodCost": 1.0,
            "periodTokens": 5.0,
            "periodTokensLowerBound": true
        })]);
        assert!(flagged[0].cost_lower_bound);
        let unflagged = totals_by_currency(&[serde_json::json!({
            "currency": "USD",
            "periodCost": 1.0,
            "periodTokens": 5.0
        })]);
        assert!(!unflagged[0].cost_lower_bound);
    }

    #[test]
    fn totals_count_known_subtotals_and_mark_partial_rows() {
        let rows = vec![
            serde_json::json!({"currency": "USD", "periodCost": 20.0, "periodTokens": 100.0}),
            serde_json::json!({
                "currency": "USD",
                "periodCost": null,
                "periodTokens": 50.0,
                "periodEstimate": {"knownSubtotalUsd": 5.0},
                "periodCostIsPartial": true
            }),
        ];
        let totals = totals_by_currency(&rows);
        assert_eq!(totals[0].cost, Some(25.0));
        assert!(totals[0].cost_lower_bound);

        let rows = vec![
            serde_json::json!({"currency": "USD", "periodCost": 20.0, "periodTokens": 100.0}),
            serde_json::json!({
                "currency": "USD",
                "periodCost": null,
                "periodCostIsPartial": true
            }),
        ];
        let totals = totals_by_currency(&rows);
        assert_eq!(totals[0].cost, Some(20.0));
        assert!(totals[0].cost_lower_bound);
    }

    #[test]
    fn totals_put_usd_first() {
        let rows = vec![
            serde_json::json!({"currency": "EUR", "periodCost": 1.0}),
            serde_json::json!({"periodCost": 2.0, "periodTokens": 5.0}),
            serde_json::json!({"currency": "USD", "periodCost": 3.0}),
        ];
        let t = totals_by_currency(&rows);
        assert_eq!(t[0].currency, "USD");
        assert_eq!(t[0].cost, Some(5.0));
        assert_eq!(t[0].sources, 2);
        assert_eq!(t[1].currency, "EUR");
    }
}
