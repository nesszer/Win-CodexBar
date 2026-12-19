//! The Usage & Spend overview (Tauri UsageSpendTab.tsx; GPUI usage_pane.rs with breakdown.rs).
//! Owned by C8: header, period picker, per-currency stats, token mix, coverage line, the
//! Providers / Models / Projects / Sessions card, the daily ledger and the data controls.
//! Trend and token activity (C9) sit in the page where Tauri puts them; Sessions (C9) is a tab.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use codexbar::core::ProviderId;
use codexbar::cost_reporting_period::CostReportingPeriod;
use codexbar::locale::LocaleKey as K;
use codexbar::settings::normalize_spend_dashboard_hidden_source_ids;
use rune::tok::TextStyle;
use rune::{
    ClipboardContent, Color, Cx, El, FileDialogOptions, FileDialogResult, Tx, col, el, row, text,
};
use rune_kit::Kit;
use serde_json::Value;

use super::data::{self, CurrencyTotal};
use super::{activity, sessions, trend};
use crate::settings::{SettingsWin, ui};

const PERIOD_OPTIONS: [&str; 5] = [
    "rolling:7",
    "rolling:30",
    "rolling:90",
    "month-to-date",
    "all",
];
const LEDGER_COLLAPSED_ROWS: usize = 30;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Providers,
    Models,
    Projects,
    Sessions,
}

#[derive(Default)]
pub struct State {
    pub summary: Option<Value>,
    pub controls_open: bool,
    pub ledger_all: bool,
    pub tab: Tab,
    pub models_all: Vec<String>,
    pub notice: Option<Result<String, String>>,
    pub export_payload: Option<String>,
}

pub fn view(s: &SettingsWin, cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    let summary = s
        .panes
        .usage_spend
        .overview
        .summary
        .clone()
        .unwrap_or_else(data::load_summary);
    let contract = summary.get("contract").cloned().unwrap_or(Value::Null);
    let tracking = tracking_on(s, &summary);
    let mut page = col()
        .key("usage-spend-overview")
        .gap(0.0)
        .child(header(s))
        .child(period_picker(s));
    if !tracking {
        page = page.child(tracking_off(s));
    } else if data::array(&summary, "rows").is_empty() {
        page = page.child(ui::note(&s.t(K::UsageSpendEmpty)).mt(20.0));
    } else {
        page = page.child(stat_strip(s, data::array(&summary, "rows")));
        if has_token_activity(&summary) {
            page = page.child(activity::view(s, cx, k, layer));
        }
        if let Some(mix) = token_mix(s, &contract) {
            page = page.child(mix);
        }
        if let Some(coverage) = coverage_line(s, &contract) {
            page = page.child(coverage);
        }
        page = page.child(spend_card(s, &summary, &contract, cx, k, layer));
        if !data::array(&contract, "daily").is_empty() {
            page = page.child(trend::view(s, cx, k, layer));
        }
        page = page.child(ledger(s, &contract));
    }
    page.child(controls(s, &summary, tracking))
}

fn tracking_on(s: &SettingsWin, summary: &Value) -> bool {
    s.settings.cost_usage_enabled
        && summary.get("costTrackingEnabled").and_then(Value::as_bool) != Some(false)
}

fn has_token_activity(summary: &Value) -> bool {
    match summary.get("tokenActivity") {
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => !fields.is_empty(),
        _ => false,
    }
}

fn words(value: &str, size: f32, weight: f32, color: Color) -> El {
    text(value).font(TextStyle::new(size, weight)).color(color)
}

fn non_empty(value: &str, fallback: &str) -> String {
    if value.is_empty() {
        fallback.to_owned()
    } else {
        value.to_owned()
    }
}

fn period_label(s: &SettingsWin, period: CostReportingPeriod, short: bool) -> String {
    match period {
        CostReportingPeriod::MonthToDate => s.t(K::CostPeriodMonthToDate),
        CostReportingPeriod::AllAvailable if short => s.t(K::CostPeriodShortAll),
        CostReportingPeriod::AllAvailable => s.t(K::CostPeriodAll),
        CostReportingPeriod::Rolling(1) => s.t(K::CostPeriodToday),
        CostReportingPeriod::Rolling(days) if short => {
            s.tf(K::CostPeriodShortDays, &[days.to_string().as_str()])
        }
        CostReportingPeriod::Rolling(days) => {
            s.tf(K::CostPeriodLastDays, &[days.to_string().as_str()])
        }
    }
}

fn token_text(s: &SettingsWin, tokens: Option<f64>) -> String {
    match tokens {
        Some(count) => format!(
            "{} {}",
            data::group_thousands(count as u64),
            s.t(K::UsageSpendTokens)
        ),
        None => "—".to_owned(),
    }
}

fn share_text_pct(share: f64) -> String {
    if share > 0.0 && share < 0.01 {
        format!("{:.1}%", share * 100.0)
    } else {
        format!("{:.0}%", share * 100.0)
    }
}

fn header(s: &SettingsWin) -> El {
    let p = ui::pal();
    let title = s.t(K::UsageSpendTitle);
    let caption = s.t(K::UsageSpendCaption);
    let refresh = s.t(K::UsageSpendRefresh);
    row()
        .key("spend-header")
        .gap(12.0)
        .center_y()
        .child(
            col()
                .key("spend-heading")
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(words(&title, 13.0, 650.0, p.text))
                .child(ui::note(&caption)),
        )
        .child(ui::button(
            "spend-refresh",
            &refresh,
            false,
            refresh_summary,
        ))
}

fn refresh_summary(s: &mut SettingsWin, _tx: &mut Tx) {
    s.panes.usage_spend.overview.summary = Some(data::load_summary());
}

fn period_picker(s: &SettingsWin) -> El {
    let p = ui::pal();
    let current = s.settings.spend_dashboard_period;
    let mut options: Vec<CostReportingPeriod> = PERIOD_OPTIONS
        .iter()
        .copied()
        .filter_map(CostReportingPeriod::parse)
        .collect();
    if !options.contains(&current) {
        options.push(current);
    }
    let mut bar = row()
        .key("spend-period")
        .mt(16.0)
        .h(30.0)
        .px(2.0)
        .py(2.0)
        .gap(2.0)
        .radius(8.0)
        .fill(ui::tint(0.03))
        .border(1.0, ui::tint(0.06));
    for (i, period) in options.into_iter().enumerate() {
        let active = period == current;
        let label = period_label(s, period, period != CostReportingPeriod::MonthToDate);
        bar = bar.child(
            el().key(format!("spend-period-{i}"))
                .role("button")
                .label(label.as_str())
                .focusable(true)
                .grow(1.0)
                .h(26.0)
                .radius(6.0)
                .center_y()
                .fill(if active {
                    ui::tint(0.06)
                } else {
                    ui::tint(0.0)
                })
                .on_press(move |w: &mut SettingsWin| {
                    if w.settings.spend_dashboard_period != period {
                        w.update(move |st| st.spend_dashboard_period = period);
                    }
                })
                .child(words(
                    &label,
                    13.0,
                    if active { 600.0 } else { 400.0 },
                    p.text,
                )),
        );
    }
    bar
}

fn tracking_off(s: &SettingsWin) -> El {
    let p = ui::pal();
    col()
        .key("tracking-off")
        .mt(20.0)
        .gap(6.0)
        .child(words(
            &s.t(K::UsageSpendTrackingOffTitle),
            13.0,
            650.0,
            p.text,
        ))
        .child(ui::note(&s.t(K::UsageSpendTrackingOffBody)))
}

fn stat(label: String, value: String) -> El {
    let p = ui::pal();
    col()
        .key(format!("stat-{label}"))
        .grow(1.0)
        .min_w(0.0)
        .child(words(&label, 12.0, 400.0, p.text_2))
        .child(words(&value, 20.0, 650.0, p.text).mt(2.0))
}

fn stat_strip(s: &SettingsWin, rows: &[Value]) -> El {
    let mut strip = col().key("spend-totals").gap(0.0);
    for (i, total) in data::totals_by_currency(rows).iter().enumerate() {
        strip = strip.child(currency_block(s, i, total));
    }
    strip
}

fn currency_block(s: &SettingsWin, index: usize, total: &CurrencyTotal) -> El {
    let p = ui::pal();
    let stats = row()
        .key("stats")
        .mt(8.0)
        .gap(12.0)
        .child(stat(
            s.t(K::UsageSpendEstimatedSpend),
            data::format_money(total.cost, &total.currency),
        ))
        .child(stat(
            s.t(K::UsageSpendTrackedTokens),
            data::format_compact(total.tokens),
        ))
        .child(stat(s.t(K::UsageSpendSources), total.sources.to_string()));
    col()
        .key(format!("currency-{index}"))
        .mt(20.0)
        .gap(0.0)
        .child(words(&total.currency, 13.0, 650.0, p.text))
        .child(ui::note(&s.t(K::UsageSpendLocalHistory)))
        .child(stats)
        .child(el().key("rule").mt(16.0).h(1.0).fill(ui::tint(0.08)))
}

fn token_mix(s: &SettingsWin, contract: &Value) -> Option<El> {
    let mix = contract.get("tokenMix")?;
    let fields = [
        (K::UsageSpendTokenInput, "inputTokens"),
        (K::UsageSpendTokenOutput, "outputTokens"),
        (K::UsageSpendTokenCacheRead, "cacheReadTokens"),
        (K::UsageSpendTokenCacheWrite, "cacheCreationTokens"),
        (K::UsageSpendTokenReasoning, "reasoningTokens"),
    ];
    if fields.iter().all(|(_, field)| mix.get(*field).is_none()) {
        return None;
    }
    let p = ui::pal();
    let cells: Vec<(String, String)> = fields
        .into_iter()
        .map(|(key, field)| (s.t(key), data::format_compact(data::num(mix, field))))
        .collect();
    let mut grid = col().key("token-mix").mt(16.0).gap(10.0);
    for (r, chunk) in cells.chunks(4).enumerate() {
        let mut line = row().key(format!("token-mix-row-{r}")).gap(12.0);
        for (c, (label, value)) in chunk.iter().enumerate() {
            line = line.child(
                col()
                    .key(format!("token-cell-{r}-{c}"))
                    .grow(1.0)
                    .min_w(0.0)
                    .child(words(label, 12.0, 400.0, p.text_2))
                    .child(words(value, 13.0, 600.0, p.text)),
            );
        }
        grid = grid.child(line);
    }
    Some(grid)
}

fn coverage_line(s: &SettingsWin, contract: &Value) -> Option<El> {
    let cov = contract.get("priceCoverage");
    let count = |key: &str| cov.and_then(|c| data::num(c, key)).unwrap_or(0.0);
    let (priced, unpriced, unmetered, estimated) = (
        count("priced"),
        count("unpriced"),
        count("unmetered"),
        count("estimated"),
    );
    let provenance = data::string(contract, "provenance");
    if priced + unpriced + unmetered + estimated == 0.0 && provenance == "unknown" {
        return None;
    }
    let mut parts = vec![
        format!("{} {priced}", s.t(K::UsageSpendPriced)),
        format!("{} {unpriced}", s.t(K::UsageSpendUnpricedCount)),
        format!("{} {unmetered}", s.t(K::UsageSpendUnmetered)),
        format!("{} {estimated}", s.t(K::UsageSpendEstimated)),
        s.t(match provenance {
            "listPriceEstimate" => K::UsageSpendApiEstimate,
            "vendorMetered" => K::UsageSpendVendorMetered,
            "mixed" => K::UsageSpendMixedSources,
            _ => K::UsageSpendUnknown,
        }),
    ];
    if contract.get("customPricingActive").and_then(Value::as_bool) == Some(true) {
        parts.push(s.t(K::UsageSpendCustomPricingActive));
    }
    Some(words(&parts.join(" · "), 12.0, 400.0, ui::pal().text_2).mt(16.0))
}

fn spend_card(
    s: &SettingsWin,
    summary: &Value,
    contract: &Value,
    cx: &mut Cx<SettingsWin>,
    k: &Kit,
    layer: &mut Vec<El>,
) -> El {
    let p = ui::pal();
    let has_models = !data::array(summary, "modelGroups").is_empty();
    let mut tab = s.panes.usage_spend.overview.tab;
    if tab == Tab::Models && !has_models {
        tab = Tab::Providers;
    }
    let mut tabs = vec![(Tab::Providers, K::UsageSpendViewProviders)];
    if has_models {
        tabs.push((Tab::Models, K::UsageSpendModels));
    }
    tabs.push((Tab::Projects, K::UsageSpendProjects));
    tabs.push((Tab::Sessions, K::UsageSpendViewSessions));

    let mut bar = row()
        .key("spend-tabs")
        .mt(28.0)
        .mb(12.0)
        .h(30.0)
        .px(2.0)
        .py(2.0)
        .gap(2.0)
        .radius(8.0)
        .fill(ui::tint(0.03))
        .border(1.0, ui::tint(0.06));
    for (i, (value, label)) in tabs.into_iter().enumerate() {
        let active = value == tab;
        let title = s.t(label);
        bar = bar.child(
            el().key(format!("spend-tab-{i}"))
                .role("button")
                .label(title.as_str())
                .focusable(true)
                .grow(1.0)
                .h(26.0)
                .radius(6.0)
                .center_y()
                .fill(if active {
                    ui::tint(0.06)
                } else {
                    ui::tint(0.0)
                })
                .on_press(move |w: &mut SettingsWin| w.panes.usage_spend.overview.tab = value)
                .child(words(
                    &title,
                    13.0,
                    if active { 600.0 } else { 400.0 },
                    p.text,
                )),
        );
    }

    let body = match tab {
        Tab::Providers => provider_rows(s, summary, contract),
        Tab::Models => models_view(s, summary),
        Tab::Projects => projects_view(s, contract),
        Tab::Sessions => sessions::view(s, cx, k, layer),
    };
    let card = col()
        .key("spend-card")
        .px(12.0)
        .py(12.0)
        .radius(6.0)
        .fill(ui::tint(0.05))
        .border(1.0, ui::tint(0.08))
        .child(body);
    col().key("spend-section").child(bar).child(card)
}

fn period_cost(row: &Value) -> f64 {
    data::num(row, "periodCost").unwrap_or(-1.0)
}

fn provider_name(row: &Value) -> String {
    let display = data::string(row, "displayName");
    if !display.is_empty() {
        return display.to_owned();
    }
    let raw = data::string(row, "providerId");
    ProviderId::from_cli_name(raw).map_or_else(
        || raw.to_owned(),
        |provider| provider.display_name().to_owned(),
    )
}

fn provider_rows(s: &SettingsWin, summary: &Value, contract: &Value) -> El {
    let mut rows: Vec<&Value> = data::array(summary, "rows").iter().collect();
    rows.sort_by(|a, b| {
        period_cost(b)
            .partial_cmp(&period_cost(a))
            .unwrap_or(Ordering::Equal)
            .then_with(|| {
                data::num(b, "periodTokens")
                    .unwrap_or(0.0)
                    .partial_cmp(&data::num(a, "periodTokens").unwrap_or(0.0))
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| provider_name(a).cmp(&provider_name(b)))
    });
    let mut list = col().key("spend-providers").gap(0.0);
    for (i, row_value) in rows.into_iter().enumerate() {
        if i > 0 {
            list = list.child(
                el().key(format!("provider-sep-{i}"))
                    .h(1.0)
                    .fill(ui::tint(0.08)),
            );
        }
        list = list.child(provider_row(s, i, row_value, contract));
    }
    list
}

fn provider_row(s: &SettingsWin, index: usize, provider: &Value, contract: &Value) -> El {
    let p = ui::pal();
    let name = provider_name(provider);
    let currency = non_empty(data::string(provider, "currency"), "USD");
    let is_contract = data::string(provider, "providerId") == data::string(contract, "providerId");
    let unpriced = contract
        .get("priceCoverage")
        .and_then(|c| data::num(c, "unpriced"))
        .unwrap_or(0.0)
        > 0.0;
    let prefix = if is_contract && unpriced { "~" } else { "" };
    let mut metric = Vec::new();
    if let Some(cost) = data::num(provider, "periodCost") {
        metric.push(format!(
            "{prefix}{}",
            data::format_money(Some(cost), &currency)
        ));
    }
    if let Some(tokens) = data::num(provider, "periodTokens") {
        metric.push(token_text(s, Some(tokens)));
    }
    let metric = if metric.is_empty() {
        "—".to_owned()
    } else {
        metric.join(" · ")
    };
    let mut detail = vec![
        format!(
            "{}: {} · {}",
            s.t(K::UsageSpendCol7d),
            data::format_money(data::num(provider, "sevenDay"), &currency),
            token_text(s, data::num(provider, "sevenDayTokens"))
        ),
        format!(
            "{}: {} · {}",
            s.t(K::UsageSpendCol30d),
            data::format_money(data::num(provider, "thirtyDay"), &currency),
            token_text(s, data::num(provider, "thirtyDayTokens"))
        ),
        data::string(provider, "source").to_owned(),
    ];
    if provider.get("refreshing").and_then(Value::as_bool) == Some(true) {
        detail.push(s.t(K::UsageSpendRefreshing));
    }
    row()
        .key(format!("provider-{index}"))
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(
            col()
                .key("names")
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(words(&name, 13.0, 600.0, p.text))
                .child(words(&detail.join(" · "), 12.0, 400.0, p.text_2).wrap()),
        )
        .child(words(&metric, 13.0, 600.0, p.text))
}

fn share_pct_row(share: Option<f64>) -> String {
    share.map_or_else(String::new, share_text_pct)
}

fn toggle_key(list: &mut Vec<String>, key: &str) {
    if let Some(pos) = list.iter().position(|item| item == key) {
        list.remove(pos);
    } else {
        list.push(key.to_owned());
    }
}

fn models_view(s: &SettingsWin, summary: &Value) -> El {
    let p = ui::pal();
    let open_keys = &s.panes.usage_spend.overview.models_all;
    let mut section = col().key("spend-models").gap(14.0);
    for (gi, group) in data::array(summary, "modelGroups").iter().enumerate() {
        let currency = non_empty(data::string(group, "currency"), "USD");
        let basis = data::string(group, "basis");
        let rows = data::array(group, "rows");
        let key = format!("{currency}:{basis}");
        let open = open_keys.contains(&key);
        let collapsed = data::num(group, "collapsedRowCount").map_or(rows.len(), |n| n as usize);
        let limit = if open {
            rows.len()
        } else {
            collapsed.min(rows.len())
        };
        let mut caption = Vec::new();
        if group.get("partial").and_then(Value::as_bool) == Some(true) {
            caption.push(s.t(K::UsageSpendPartialModelBreakdown));
        }
        caption.push(s.t(if basis == "tokens" {
            K::UsageSpendTrackedTokens
        } else {
            K::UsageSpendEstimatedSpend
        }));
        let mut block = col()
            .key(format!("model-group-{gi}"))
            .gap(6.0)
            .child(ui::note(&caption.join(" · ")));
        for (ri, model) in rows.iter().take(limit).enumerate() {
            block = block.child(model_row(
                s,
                format!("model-{gi}-{ri}"),
                model,
                basis,
                &currency,
            ));
        }
        if rows.len() > collapsed {
            let label = if open {
                s.t(K::UsageSpendShowLess)
            } else {
                format!("{} ({})", s.t(K::UsageSpendShowAll), rows.len())
            };
            let group_key = key.clone();
            block = block.child(
                row()
                    .key(format!("spend-models-all-{gi}"))
                    .role("button")
                    .label(label.as_str())
                    .focusable(true)
                    .mt(4.0)
                    .py(6.0)
                    .on_press(move |w: &mut SettingsWin| {
                        toggle_key(&mut w.panes.usage_spend.overview.models_all, &group_key)
                    })
                    .child(words(&label, 12.5, 600.0, p.accent)),
            );
        }
        section = section.child(block);
    }
    section
}

fn model_row(s: &SettingsWin, key: String, model: &Value, basis: &str, currency: &str) -> El {
    let p = ui::pal();
    let name = data::string(model, "model");
    let provider = data::string(model, "providerName");
    let value = match (
        basis != "tokens",
        data::num(model, "costUsd"),
        data::num(model, "totalTokens"),
    ) {
        (true, Some(cost), _) => data::format_money(Some(cost), currency),
        (_, _, Some(tokens)) => format!(
            "{} {}",
            data::format_compact(Some(tokens)),
            s.t(K::UsageSpendTokens)
        ),
        _ => "—".to_owned(),
    };
    let share = share_pct_row(data::num(model, "share").map(|value| value));
    row()
        .key(key)
        .py(6.0)
        .gap(12.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(words(name, 13.0, 400.0, p.text))
                .child(words(provider, 12.0, 400.0, p.text_2)),
        )
        .child(words(&share, 12.0, 400.0, p.text_2))
        .child(words(&value, 13.0, 600.0, p.text))
}

fn is_chat(project: &Value) -> bool {
    project.get("isProjectless").and_then(Value::as_bool) == Some(true)
}

fn plain_usd(estimate: Option<&Value>) -> String {
    let Some(e) = estimate else {
        return data::format_money(None, "USD");
    };
    let known = data::num(e, "knownUsd").unwrap_or(0.0);
    let partial = data::num(e, "unknownTokens").unwrap_or(0.0) > 0.0;
    format!(
        "{}{}",
        if partial { "~" } else { "" },
        data::format_money(Some(known), "USD")
    )
}

fn list_row(key: String, title: &str, caption: &str, value: &str) -> El {
    let p = ui::pal();
    row()
        .key(key)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(words(title, 13.0, 600.0, p.text))
                .child(words(caption, 12.0, 400.0, p.text_2).wrap()),
        )
        .child(words(value, 13.0, 600.0, p.text))
}

fn projects_view(s: &SettingsWin, contract: &Value) -> El {
    let p = ui::pal();
    let projects = data::array(contract, "projects");
    let (chats, rows): (Vec<&Value>, Vec<&Value>) =
        projects.iter().partition(|project| is_chat(project));
    let period = CostReportingPeriod::parse(data::string(contract, "reportingPeriod"))
        .unwrap_or(s.settings.spend_dashboard_period);
    let period_text = period_label(s, period, false);
    let mut caption = s.tf(K::UsageSpendProjectsPeriodCaption, &[period_text.as_str()]);
    if data::string(contract, "projectSourceStatus") != "complete" {
        caption = format!("{caption} · {}", s.t(K::UsageSpendPartialHistory));
    }
    caption.push('.');
    let mut card = col()
        .key("spend-projects")
        .gap(0.0)
        .child(ui::note(&caption).mb(8.0));
    if projects.is_empty() {
        return card.child(ui::note(&s.t(K::UsageSpendNoProjects)));
    }
    for (i, project) in rows.iter().enumerate() {
        card = card.child(list_row(
            format!("project-{i}"),
            data::string(project, "displayName"),
            data::string(project, "path"),
            &plain_usd(project.get("costEstimate")),
        ));
    }
    if !chats.is_empty() {
        let mut block = col().key("spend-chats").mt(16.0).gap(0.0).child(words(
            &s.t(K::UsageSpendIndependentChats),
            16.0,
            650.0,
            p.text,
        ));
        for (i, chat) in chats.iter().enumerate() {
            let sessions_count = data::num(chat, "sessionCount").unwrap_or(0.0) as u64;
            let mut meta = format!("{}: {sessions_count}", s.t(K::UsageSpendConversations));
            let top_model = data::string(chat, "topModel");
            if !top_model.is_empty() {
                meta = format!("{meta} · {top_model}");
            }
            block = block.child(list_row(
                format!("chat-{i}"),
                &s.t(K::UsageSpendIndependentChat),
                &meta,
                &plain_usd(chat.get("costEstimate")),
            ));
        }
        card = card.child(block);
    }
    card
}

fn ledger(s: &SettingsWin, contract: &Value) -> El {
    let p = ui::pal();
    let all = s.panes.usage_spend.overview.ledger_all;
    let mut days: Vec<&Value> = data::array(contract, "daily").iter().collect();
    days.sort_by(|a, b| data::string(b, "day").cmp(data::string(a, "day")));
    let total = days.len();
    let shown = if all {
        total
    } else {
        total.min(LEDGER_COLLAPSED_ROWS)
    };
    let mut section = col()
        .key("spend-ledger")
        .mt(28.0)
        .gap(0.0)
        .child(words(&s.t(K::UsageSpendDailyLedger), 16.5, 700.0, p.text))
        .child(ui::note(&s.t(K::UsageSpendDailyLedgerHelper)).mb(8.0));
    if days.is_empty() {
        return section.child(ui::note(&s.t(K::UsageSpendNoDailyData)));
    }
    let head = |text_value: String, weight: f32| words(&text_value, 12.0, weight, p.text_2);
    let mut table = col().key("ledger-table").gap(0.0).child(
        row()
            .key("ledger-head")
            .py(6.0)
            .gap(12.0)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(head(s.t(K::UsageSpendColDate), 400.0)),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(head(s.t(K::UsageSpendColCost), 400.0)),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(head(s.t(K::UsageSpendColTokens), 400.0)),
            ),
    );
    for (i, day) in days.iter().take(shown).enumerate() {
        let cost = data::num(day, "costUsd").map_or_else(
            || s.t(K::UsageSpendUnknown),
            |c| data::format_money(Some(c), "USD"),
        );
        let tokens = data::num(day, "totalTokens").map_or_else(
            || s.t(K::UsageSpendUnknown),
            |t| {
                format!(
                    "{} {}",
                    data::group_thousands(t as u64),
                    s.t(K::UsageSpendTokens)
                )
            },
        );
        table = table.child(
            row()
                .key(format!("ledger-row-{i}"))
                .py(6.0)
                .gap(12.0)
                .child(col().grow(1.0).min_w(0.0).child(words(
                    data::string(day, "day"),
                    13.0,
                    400.0,
                    p.text,
                )))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(words(&cost, 13.0, 400.0, p.text)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(words(&tokens, 13.0, 400.0, p.text)),
                ),
        );
    }
    section = section.child(table);
    if total > LEDGER_COLLAPSED_ROWS {
        let label = if all {
            s.t(K::UsageSpendShowLess)
        } else {
            format!("{} ({total})", s.t(K::UsageSpendShowAll))
        };
        section = section.child(
            row()
                .key("spend-ledger-all")
                .role("button")
                .label(label.as_str())
                .focusable(true)
                .mt(8.0)
                .py(6.0)
                .on_press(move |w: &mut SettingsWin| w.panes.usage_spend.overview.ledger_all = !all)
                .child(words(&label, 12.5, 600.0, p.accent)),
        );
    }
    section
}

fn controls(s: &SettingsWin, summary: &Value, tracking: bool) -> El {
    let p = ui::pal();
    let open = s.panes.usage_spend.overview.controls_open;
    let heading = format!(
        "{} {}",
        if open { "▼" } else { "▶" },
        s.t(K::UsageSpendDataControls)
    );
    let summary_row = row()
        .key("spend-controls-summary")
        .mt(28.0)
        .py(6.0)
        .role("button")
        .label(heading.as_str())
        .focusable(true)
        .on_press(move |w: &mut SettingsWin| w.panes.usage_spend.overview.controls_open = !open)
        .child(words(&heading, 13.0, 600.0, p.text));
    let section = col().key("spend-controls").gap(0.0).child(summary_row);
    if !open {
        return section;
    }
    let settings = &s.settings;
    let track_label = s.t(K::UsageSpendTrackCosts);
    let track_help = s.t(K::UsageSpendTrackCostsHelper);
    let mut fields = vec![ui::field(
        "spend-track-row",
        &track_label,
        Some(track_help.as_str()),
        ui::toggle("spend-track-costs", settings.cost_usage_enabled, flip_track),
    )];
    if tracking {
        let codex_label = s.t(K::UsageSpendOpenCodexImport);
        fields.push(ui::field(
            "spend-opencodex-row",
            &codex_label,
            None,
            ui::toggle(
                "spend-opencodex",
                settings.open_codex_usage_logs_enabled,
                flip_opencodex,
            ),
        ));
        if settings.open_codex_usage_logs_enabled {
            let hide_label = s.t(K::UsageSpendHideNativeCodex);
            fields.push(ui::field(
                "spend-hide-row",
                &hide_label,
                None,
                ui::toggle(
                    "spend-hide-native",
                    settings.hide_native_codex_cost_when_open_codex_present,
                    flip_hide_native,
                ),
            ));
        }
        fields.push(sources_block(s, summary));
    }
    fields.push(buttons_row(s));
    let footer = s
        .panes
        .usage_spend
        .overview
        .notice
        .as_ref()
        .map(|notice| match notice {
            Ok(message) => words(message, 12.0, 400.0, p.text_2),
            Err(message) => words(message, 12.0, 400.0, p.error),
        });
    section.child(ui::group("spend-controls-body", None, fields, footer))
}

fn flip_track(s: &mut SettingsWin, on: bool) {
    s.update(|st| st.cost_usage_enabled = on);
}

fn flip_opencodex(s: &mut SettingsWin, on: bool) {
    s.update(|st| st.open_codex_usage_logs_enabled = on);
}

fn flip_hide_native(s: &mut SettingsWin, on: bool) {
    s.update(|st| st.hide_native_codex_cost_when_open_codex_present = on);
}

fn sources_block(s: &SettingsWin, summary: &Value) -> El {
    let p = ui::pal();
    let hidden = &s.settings.spend_dashboard_hidden_source_ids;
    let ids: BTreeSet<String> = data::array(summary, "rows")
        .iter()
        .map(|entry| data::string(entry, "providerId").to_ascii_lowercase())
        .chain(hidden.iter().cloned())
        .filter(|id| !id.is_empty())
        .collect();
    let mut sources: Vec<(String, String)> = ids
        .into_iter()
        .map(|id| {
            let name = ProviderId::from_cli_name(&id)
                .map_or_else(|| id.clone(), |provider| provider.display_name().to_owned());
            (id, name)
        })
        .collect();
    sources.sort_by(|a, b| a.1.cmp(&b.1));
    let mut block = col().key("spend-sources").py(10.0).gap(6.0).child(words(
        &s.t(K::UsageSpendSources),
        12.0,
        400.0,
        p.text_2,
    ));
    for (i, (id, name)) in sources.iter().enumerate() {
        block = block.child(source_checkbox(i, id, name, !hidden.contains(id)));
    }
    block
}

fn source_checkbox(index: usize, id: &str, name: &str, checked: bool) -> El {
    let p = ui::pal();
    let id = id.to_owned();
    let box_el = el()
        .key("box")
        .size(14.0, 14.0)
        .radius(3.0)
        .border(1.0, if checked { p.accent } else { ui::tint(0.3) })
        .fill(if checked { p.accent } else { ui::tint(0.0) });
    row()
        .key(format!("spend-source-{index}"))
        .role("checkbox")
        .label(name)
        .checked(checked)
        .focusable(true)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .on_press(move |w: &mut SettingsWin| {
            let mut hidden = w.settings.spend_dashboard_hidden_source_ids.clone();
            toggle_key(&mut hidden, &id);
            let normalized = normalize_spend_dashboard_hidden_source_ids(hidden);
            w.update(move |st| st.spend_dashboard_hidden_source_ids = normalized);
        })
        .child(box_el)
        .child(words(name, 13.0, 400.0, p.text))
}

fn buttons_row(s: &SettingsWin) -> El {
    row()
        .key("spend-buttons")
        .mt(10.0)
        .gap(8.0)
        .center_y()
        .child(ui::button(
            "spend-copy",
            &s.t(K::UsageSpendCopyJson),
            false,
            copy_json,
        ))
        .child(ui::button(
            "spend-save",
            &s.t(K::UsageSpendSaveJson),
            false,
            save_json,
        ))
        .child(el().key("spacer").grow(1.0))
        .child(ui::button(
            "spend-share",
            &s.t(K::UsageSpendShare),
            false,
            share_stats,
        ))
}

fn current_summary(s: &SettingsWin) -> Value {
    s.panes
        .usage_spend
        .overview
        .summary
        .clone()
        .unwrap_or_else(data::load_summary)
}

fn copy_json(s: &mut SettingsWin, tx: &mut Tx) {
    let summary = current_summary(s);
    let notice = match data::export_payload(&summary, &s.settings.spend_dashboard_hidden_source_ids)
    {
        Ok(payload) => {
            tx.copy_rich(ClipboardContent::new(payload));
            Ok(s.t(K::PanelCopied))
        }
        Err(message) => Err(message),
    };
    s.panes.usage_spend.overview.notice = Some(notice);
}

fn save_json(s: &mut SettingsWin, tx: &mut Tx) {
    let summary = current_summary(s);
    match data::export_payload(&summary, &s.settings.spend_dashboard_hidden_source_ids) {
        Ok(payload) => {
            s.panes.usage_spend.overview.export_payload = Some(payload);
            let options = FileDialogOptions {
                title: s.t(K::UsageSpendSaveJson),
                file_name: Some(data::export_file_name(&summary)),
                filters: vec![("JSON".to_owned(), vec!["json".to_owned()])],
                ..Default::default()
            };
            tx.save_file(options, answer_save);
        }
        Err(message) => s.panes.usage_spend.overview.notice = Some(Err(message)),
    }
}

fn answer_save(s: &mut SettingsWin, result: FileDialogResult, _tx: &mut Tx) {
    let Some(payload) = s.panes.usage_spend.overview.export_payload.take() else {
        return;
    };
    let notice = match result {
        Ok(Some(path)) => match data::write_export(&path, &payload) {
            Ok(()) => Ok(format!("{} {}", s.t(K::Saved), path.display())),
            Err(message) => Err(message),
        },
        Ok(None) => return,
        Err(error) => Err(error.0),
    };
    s.panes.usage_spend.overview.notice = Some(notice);
}

fn share_stats(s: &mut SettingsWin, tx: &mut Tx) {
    let summary = current_summary(s);
    let rows = data::array(&summary, "rows");
    let notice = if rows.is_empty() {
        Err(s.t(K::UsageSpendShareEmpty))
    } else {
        let mut lines = vec![s.t(K::UsageSpendTitle)];
        for total in data::totals_by_currency(rows) {
            lines.push(format!(
                "{}: {} {} · {} {}",
                total.currency,
                s.t(K::UsageSpendEstimatedSpend),
                data::format_money(total.cost, &total.currency),
                s.t(K::UsageSpendTrackedTokens),
                data::format_compact(total.tokens)
            ));
        }
        tx.copy_rich(ClipboardContent::new(lines.join("\n")));
        Ok(s.t(K::PanelCopied))
    };
    s.panes.usage_spend.overview.notice = Some(notice);
}
