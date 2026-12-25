//! Usage & Spend breakdown views ported from UsageSpendProviderGroups,
//! UsageSpendModelRanking, the TokenMix stat grid and ProjectsPanel /
//! ProjectConversations.

use crate::KeyboardFocus;
use std::collections::{HashMap, HashSet};

use gpui::{ElementId, Role, Stateful, relative};

use super::*;

/// PROVIDER_MODEL_DISPLAY_LIMIT.
const PROVIDER_MODEL_LIMIT: usize = 6;
/// PROJECT_INITIAL_ROWS.
const PROJECT_INITIAL_ROWS: usize = 8;
/// CONVERSATION_INITIAL_ROWS / CONVERSATION_MAX_ROWS.
const CONVERSATION_INITIAL_ROWS: usize = 8;
const CONVERSATION_MAX_ROWS: usize = 50;
/// `calc(2.5ch + 10px)` at the 11px caption size.
const CONVERSATION_INDENT: f32 = 27.3;

/// Expanded/collapsed state the React views keep in component state.
#[derive(Default)]
pub struct BreakdownState {
    pub collapsed: HashSet<String>,
    pub provider_models_all: HashSet<String>,
    pub ranking_all: HashSet<String>,
    pub projects_all: HashSet<String>,
    pub expanded_projects: HashSet<String>,
    pub conversations_all: HashSet<String>,
    pub perf_open: HashSet<String>,
}

pub(super) fn flip(set: &mut HashSet<String>, id: &str) {
    if !set.remove(id) {
        set.insert(id.to_string());
    }
}

/// `credential-btn credential-btn--secondary` with a runtime id.
pub(super) fn small_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
) -> Stateful<Div> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .focus_ring(crate::theme::current().accent)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex_none()
        .h(px(27.0))
        .px(px(12.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.0))
        .border_1()
        .border_color(white(0.10))
        .bg(white(0.06))
        .hover(|s| s.bg(white(0.10)))
        .text_size(px(12.48))
        .font_weight(FontWeight(600.0))
        .text_color(rgb(crate::theme::current().text_2))
        .whitespace_nowrap()
        .child(label)
}

/// `spendModelShareText`: whole percent, one decimal under 1%.
pub fn share_text(share: f64) -> String {
    if share > 0.0 && share < 0.01 {
        format!("{:.1}%", share * 100.0)
    } else {
        format!("{:.0}%", share * 100.0)
    }
}

/// `$X.XX` with "~" when part of the cost is unknown (project rows).
fn plain_usd(estimate: Option<&Value>) -> String {
    let known = estimate.and_then(|e| num(e, "knownUsd")).unwrap_or(0.0);
    let partial = estimate
        .and_then(|e| num(e, "unknownTokens"))
        .unwrap_or(0.0)
        > 0.0;
    format!("{}${known:.2}", if partial { "~" } else { "" })
}

fn seconds(ms: f64) -> String {
    format!("{:.1}", ms / 1000.0)
}

impl SettingsView {
    fn show_all_label(&self, all: bool, total: usize) -> SharedString {
        let lang = self.lang();
        if all {
            get_text(lang, K::UsageSpendShowLess).into()
        } else {
            format!("{} ({total})", get_text(lang, K::UsageSpendShowAll)).into()
        }
    }

    /// TokenMix: five compact cells; hidden when the source records none.
    pub(super) fn token_mix(&self, contract: &Value) -> Option<Div> {
        let lang = self.lang();
        let mix = contract.get("tokenMix")?;
        let cells = [
            (K::UsageSpendTokenInput, "inputTokens"),
            (K::UsageSpendTokenOutput, "outputTokens"),
            (K::UsageSpendTokenCacheRead, "cacheReadTokens"),
            (K::UsageSpendTokenCacheWrite, "cacheCreationTokens"),
            (K::UsageSpendTokenReasoning, "reasoningTokens"),
        ];
        if cells.iter().all(|(_, k)| num(mix, k).is_none()) {
            return None;
        }
        // Four equal columns, like the CSS grid; the last row keeps its gaps.
        let mut grid = div().mt(px(16.0)).flex().flex_col().gap(px(12.0));
        for chunk in cells.chunks(4) {
            let mut line = div().flex().gap(px(12.0));
            for i in 0..4 {
                let Some((key, field)) = chunk.get(i) else {
                    line = line.child(div().flex_1());
                    continue;
                };
                line = line.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .h(px(15.0))
                                .text_size(px(12.0))
                                .text_color(rgb(crate::theme::current().text_2))
                                .child(get_text(lang, *key)),
                        )
                        .child(
                            div()
                                .mt(px(2.0))
                                .h(px(16.0))
                                .text_size(px(13.0))
                                .font_weight(FontWeight(600.0))
                                .child(token_mix_text(contract, num(mix, field))),
                        ),
                );
            }
            grid = grid.child(line);
        }
        Some(grid)
    }

    /// The Models view: one ranking per currency group (UsageSpendModelRanking).
    pub(super) fn models_view(&self, summary: &Value, cx: &mut Context<Self>) -> Div {
        let lang = self.lang();
        let mut col = div().flex().flex_col();
        for (gi, group) in array(summary, "modelGroups").iter().enumerate() {
            let currency = string(group, "currency").to_string();
            let basis = string(group, "basis");
            let partial = group.get("partial").and_then(Value::as_bool) == Some(true);
            let rows = array(group, "rows");
            let collapsed_count =
                num(group, "collapsedRowCount").unwrap_or(rows.len() as f64) as usize;
            let all = self.spend.breakdown.ranking_all.contains(&currency);
            let visible = if all {
                rows.len()
            } else {
                rows.len().min(collapsed_count)
            };
            let mut caption = Vec::new();
            if partial {
                caption.push(get_text(lang, K::UsageSpendPartialModelBreakdown));
            }
            match basis {
                "cost" => caption.push(get_text(lang, K::UsageSpendEstimatedSpend)),
                "tokens" => caption.push(get_text(lang, K::UsageSpendTrackedTokens)),
                _ => {}
            }
            let mut list = div().mt(px(22.0)).flex().flex_col();
            for row in &rows[..visible] {
                let share = num(row, "share");
                let value = if basis != "tokens" && num(row, "costUsd").is_some() {
                    format_money(num(row, "costUsd"), &currency)
                } else if let Some(tokens) = num(row, "totalTokens") {
                    let compact = format_compact(Some(tokens));
                    if basis == "tokens" {
                        compact
                    } else {
                        format!("{compact} {}", get_text(lang, K::UsageSpendTokens))
                    }
                } else {
                    "—".to_string()
                };
                let line = div()
                    .flex()
                    .gap(px(16.0))
                    .text_size(px(13.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(16.0))
                                    .line_height(px(16.0))
                                    .truncate()
                                    .child(string(row, "model").to_string()),
                            )
                            .child(
                                Self::caption(string(row, "providerName").to_string()).mb(px(8.0)),
                            ),
                    )
                    .when_some(share, |d, s| {
                        d.child(div().flex_none().h(px(16.0)).child(share_text(s)))
                    })
                    .child(
                        div()
                            .flex_none()
                            .h(px(16.0))
                            .when(share.is_none(), |d| d.mr(px(16.0)))
                            .child(value),
                    );
                list = list.child(
                    div()
                        .flex_none()
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(white(0.08))
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(line)
                        .when_some(share, |d, s| {
                            d.child(
                                div().h(px(4.0)).rounded(px(2.0)).bg(white(0.08)).child(
                                    div()
                                        .h_full()
                                        .w(relative(s.clamp(0.0, 1.0) as f32))
                                        .rounded(px(2.0))
                                        .bg(rgb(crate::theme::current().accent)),
                                ),
                            )
                        }),
                );
            }
            let mut block = div()
                .when(gi > 0, |d| d.mt(px(16.0)))
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(16.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight(650.0))
                        .child(currency.clone()),
                );
            if !caption.is_empty() {
                block = block.child(Self::caption(caption.join(" ")));
            }
            block = block.child(list);
            if collapsed_count < rows.len() {
                let key = currency.clone();
                block = block.child(
                    div().mt(px(8.0)).flex().child(
                        small_button(
                            SharedString::from(format!("spend-rank-all-{currency}")),
                            self.show_all_label(all, rows.len()),
                        )
                        .on_press(cx.listener(move |this, _, _, cx| {
                            flip(&mut this.spend.breakdown.ranking_all, &key);
                            cx.notify();
                        })),
                    ),
                );
            }
            col = col.child(block);
        }
        col
    }

    /// Provider group model rows (UsageSpendProviderGroups, expanded part).
    pub(super) fn provider_models(
        &self,
        provider: &str,
        contract: &Value,
        icon: impl Fn() -> AnyElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.lang();
        let models = array(contract, "models");
        let partial = contract
            .get("historyCoverageEstablished")
            .and_then(Value::as_bool)
            != Some(true);
        let all = self.spend.breakdown.provider_models_all.contains(provider);
        let shown = if all {
            models.len()
        } else {
            models.len().min(PROVIDER_MODEL_LIMIT)
        };
        let mut col = div().mt(px(8.0)).flex().flex_col();
        if models.len() > 1 || partial {
            col = col.child(
                div()
                    .h(px(16.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight(650.0))
                    .child(get_text(lang, K::UsageSpendModels)),
            );
        }
        if partial {
            col = col.child(
                Self::caption(get_text(lang, K::UsageSpendPartialModelBreakdown)).mb(px(8.0)),
            );
        }
        for model in &models[..shown] {
            let tokens = match num(model, "totalTokens") {
                Some(n) => format!(
                    "{} {}",
                    group_thousands(n.max(0.0).round() as u64),
                    get_text(lang, K::UsageSpendTokens)
                ),
                None => get_text(lang, K::UsageSpendUnknown),
            };
            let custom = model.get("customPricing").and_then(Value::as_bool) == Some(true);
            let detail = if custom {
                format!("{tokens} · {}", get_text(lang, K::UsageSpendCustomPricing))
            } else {
                tokens
            };
            let cost = match num(model, "costUsd") {
                Some(c) => format_money(Some(c), "USD"),
                None => get_text(lang, K::UsageSpendUnpriced),
            };
            col = col.child(
                div()
                    .flex_none()
                    .py(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .text_size(px(16.0))
                    .child(icon())
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .h(px(18.0))
                                    .line_height(px(18.0))
                                    .truncate()
                                    .child(string(model, "model").to_string()),
                            )
                            .child(Self::caption(detail)),
                    )
                    .child(div().flex_none().child(cost)),
            );
        }
        if models.len() > PROVIDER_MODEL_LIMIT {
            let key = provider.to_string();
            col = col.child(
                div().flex().child(
                    small_button(
                        SharedString::from(format!("spend-models-all-{provider}")),
                        self.show_all_label(all, models.len()),
                    )
                    .on_press(cx.listener(move |this, _, _, cx| {
                        flip(&mut this.spend.breakdown.provider_models_all, &key);
                        cx.notify();
                    })),
                ),
            );
        }
        col
    }

    /// ProjectsPanel: projects, then independent chats in their own region.
    pub(super) fn projects_view(&self, contract: &Value, cx: &mut Context<Self>) -> Div {
        let lang = self.lang();
        let projects = array(contract, "projects");
        let is_chat = |p: &&Value| p.get("isProjectless").and_then(Value::as_bool) == Some(true);
        let project_rows: Vec<&Value> = projects.iter().filter(|p| !is_chat(p)).collect();
        let chat_rows: Vec<&Value> = projects.iter().filter(is_chat).collect();
        let status = contract.get("projectSourceStatus").and_then(Value::as_str);
        let partial = status.is_some_and(|s| s != "complete");
        let period = CostReportingPeriod::parse(string(contract, "reportingPeriod"))
            .unwrap_or(self.settings.spend_dashboard_period);
        let mut caption = format_locale(
            lang,
            K::UsageSpendProjectsPeriodCaption,
            &[self.period_label(period, false).as_ref()],
        );
        if partial {
            caption.push_str(" · ");
            caption.push_str(&get_text(lang, K::UsageSpendPartialHistory));
        }
        caption.push('.');
        let mut col = div()
            .flex()
            .flex_col()
            .child(Self::caption(caption).mt(px(4.0)).mb(px(8.0)));
        if project_rows.is_empty() {
            col = col.child(Self::caption(get_text(lang, K::UsageSpendNoProjects)));
        } else {
            col = col.child(self.project_rows("projects", &project_rows, contract, false, cx));
        }
        if !chat_rows.is_empty() {
            col = col.child(
                div()
                    .mt(px(16.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(18.0))
                            .mb(px(4.0))
                            .text_size(px(16.0))
                            .font_weight(FontWeight::BOLD)
                            .child(get_text(lang, K::UsageSpendIndependentChats)),
                    )
                    .child(self.project_rows("chats", &chat_rows, contract, true, cx)),
            );
        }
        col
    }

    fn project_rows(
        &self,
        list_id: &'static str,
        rows: &[&Value],
        contract: &Value,
        independent: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.lang();
        let all = self.spend.breakdown.projects_all.contains(list_id);
        let shown = if all {
            rows.len()
        } else {
            rows.len().min(PROJECT_INITIAL_ROWS)
        };
        let hide = self.settings.hide_personal_info;
        let shared_names = if hide {
            HashSet::new()
        } else {
            shared_project_names(rows)
        };
        let mut conversations_by_project: HashMap<&str, Vec<&Value>> = HashMap::new();
        if !self.spend.breakdown.expanded_projects.is_empty() {
            for session in array(contract, "conversations") {
                conversations_by_project
                    .entry(string(session, "projectId"))
                    .or_default()
                    .push(session);
            }
        }
        let mut list = div().mt(px(2.0)).flex().flex_col().gap(px(6.0));
        for (i, project) in rows[..shown].iter().enumerate() {
            let id = string(project, "id").to_string();
            let name = string(project, "displayName").to_string();
            let expanded = self.spend.breakdown.expanded_projects.contains(&id);
            let path = if hide {
                None
            } else {
                project.get("path").and_then(Value::as_str)
            };
            let shares_name = shared_names.contains(name.as_str());
            let mut meta = String::new();
            if independent {
                meta.push_str(&get_text(lang, K::UsageSpendIndependentChat));
                meta.push_str(" · ");
            }
            meta.push_str(&format!(
                "{} {}",
                num(project, "sessionCount").unwrap_or(0.0) as u64,
                get_text(lang, K::UsageSpendConversations)
            ));
            if let Some(m) = project.get("topModel").and_then(Value::as_str) {
                meta.push_str(" · ");
                meta.push_str(m);
            }
            let mut left = div()
                .flex_1()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(16.0))
                        .line_height(px(16.0))
                        .font_weight(FontWeight::BOLD)
                        .truncate()
                        .child(name.clone()),
                )
                .child(Self::caption(meta).mb(px(8.0)));
            if let Some(path) = path.filter(|_| shares_name) {
                left = left.child(Self::caption(path.to_string()).mb(px(8.0)).truncate());
            }
            let toggle_id = id.clone();
            let mut section = div()
                .flex_none()
                .px(px(12.0))
                .py(px(10.0))
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(SharedString::from(format!("spend-{list_id}-{i}")))
                        .focus_ring(crate::theme::current().accent)
                        .role(Role::Button)
                        .aria_label(name.clone())
                        .aria_expanded(expanded)
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .text_size(px(13.33))
                        .cursor_pointer()
                        .child(left)
                        .child(
                            div()
                                .flex_none()
                                .child(plain_usd(project.get("costEstimate"))),
                        )
                        .child(div().flex_none().text_size(px(10.0)).child(if expanded {
                            "▾"
                        } else {
                            "▸"
                        }))
                        .on_press(cx.listener(move |this, _, _, cx| {
                            flip(&mut this.spend.breakdown.expanded_projects, &toggle_id);
                            cx.notify();
                        })),
                );
            if expanded {
                let conversations = conversations_by_project
                    .get(id.as_str())
                    .map_or(&[][..], Vec::as_slice);
                section = section.child(self.conversations(&id, conversations, cx));
            }
            list = list.child(section);
        }
        let mut col = div().flex().flex_col().child(list);
        if rows.len() > PROJECT_INITIAL_ROWS {
            col = col.child(
                div().mt(px(8.0)).flex().child(
                    small_button(
                        SharedString::from(format!("spend-{list_id}-all")),
                        self.show_all_label(all, rows.len()),
                    )
                    .on_press(cx.listener(move |this, _, _, cx| {
                        flip(&mut this.spend.breakdown.projects_all, list_id);
                        cx.notify();
                    })),
                ),
            );
        }
        col
    }

    /// ProjectConversations: ranked rows with turn performance and tools.
    fn conversations(&self, project: &str, sessions: &[&Value], cx: &mut Context<Self>) -> Div {
        let capped = &sessions[..sessions.len().min(CONVERSATION_MAX_ROWS)];
        let all = self.spend.breakdown.conversations_all.contains(project);
        let shown = if all {
            capped.len()
        } else {
            capped.len().min(CONVERSATION_INITIAL_ROWS)
        };
        let mut col = div()
            .mt(px(9.0))
            .pt(px(8.0))
            .border_t_1()
            .border_color(white(0.08))
            .flex()
            .flex_col()
            .gap(px(5.0));
        for (i, session) in capped[..shown].iter().enumerate() {
            let sid = string(session, "id").to_string();
            let mut row = div().flex().flex_col().gap(px(3.0)).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .text_size(px(16.0))
                    .child(
                        div()
                            .flex_none()
                            .w(px(CONVERSATION_INDENT - 10.0))
                            .flex()
                            .justify_end()
                            .child(Self::caption(format!("#{}", i + 1))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .child(string(session, "displayTitle").to_string()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(plain_usd(session.get("costEstimate"))),
                    ),
            );
            if let Some(perf) = session.get("turnPerformance").filter(|p| p.is_object()) {
                row = row.child(self.turn_performance(&sid, perf, cx));
            }
            row = row.child(self.tool_activity(&format!("proj:{sid}"), &sid, cx));
            col = col.child(row);
        }
        if capped.len() > CONVERSATION_INITIAL_ROWS {
            let key = project.to_string();
            col = col.child(
                div().flex().child(
                    small_button(
                        SharedString::from(format!("spend-conv-all-{project}")),
                        self.show_all_label(all, capped.len()),
                    )
                    .on_press(cx.listener(move |this, _, _, cx| {
                        flip(&mut this.spend.breakdown.conversations_all, &key);
                        cx.notify();
                    })),
                ),
            );
        }
        col
    }

    /// TurnPerformance: one summary line plus a details disclosure.
    fn turn_performance(&self, sid: &str, perf: &Value, cx: &mut Context<Self>) -> Div {
        let lang = self.lang();
        let t = |k| get_text(lang, k);
        let unit = t(K::UsageSpendTokensPerSecond);
        let secs = |v: Option<f64>| match v {
            Some(ms) => format!("{} {}", seconds(ms), t(K::UsageSpendSeconds)),
            None => "—".to_string(),
        };
        let rate = |v: Option<f64>| format!("{:.1}", v.unwrap_or(0.0));
        let null = Value::Null;
        let details = perf.get("details").unwrap_or(&null);
        let open = self.spend.breakdown.perf_open.contains(sid);
        let key = sid.to_string();
        let mut col = div()
            .pl(px(CONVERSATION_INDENT))
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(Self::caption(format!(
                "{}: {} {unit} · {}: {} · {}: {}",
                t(K::UsageSpendTurnOutput),
                rate(num(perf, "outputTokensPerSecond")),
                t(K::UsageSpendFirstToken),
                secs(num(perf, "medianFirstTokenMilliseconds")),
                t(K::UsageSpendTurnDuration),
                secs(num(perf, "medianDurationMilliseconds")),
            )))
            .child(
                div()
                    .id(SharedString::from(format!("spend-perf-{sid}")))
                    .focus_ring(crate::theme::current().accent)
                    .role(Role::Button)
                    .aria_label(t(K::UsageSpendPerformanceDetails))
                    .aria_expanded(open)
                    .cursor_pointer()
                    .child(Self::caption(format!(
                        "{} {}",
                        if open { "▾" } else { "▸" },
                        t(K::UsageSpendPerformanceDetails)
                    )))
                    .on_press(cx.listener(move |this, _, _, cx| {
                        flip(&mut this.spend.breakdown.perf_open, &key);
                        cx.notify();
                    })),
            );
        if open {
            let p95 = |k| match num(details, k) {
                None => t(K::UsageSpendNeedsTwentyTurns),
                v => secs(v),
            };
            let middle = match (
                num(details, "outputRateLowerQuartile"),
                num(details, "outputRateUpperQuartile"),
            ) {
                (Some(lo), Some(hi)) => format!("{lo:.1}–{hi:.1} {unit}"),
                _ => t(K::UsageSpendNeedsFourTurns),
            };
            let cached = match num(details, "cachedInputFraction") {
                Some(f) => format!("{}: {}%", t(K::UsageSpendCachedInput), (f * 100.0).round()),
                None => format!(
                    "{}: {}",
                    t(K::UsageSpendCachedInput),
                    t(K::UsageSpendCacheUnavailable)
                ),
            };
            let mut body = div()
                .pt(px(4.0))
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(Self::caption(t(K::UsageSpendPerformanceCaveat)))
                .child(Self::caption(format!(
                    "{}: {}",
                    t(K::UsageSpendP95Duration),
                    p95("p95DurationMilliseconds")
                )))
                .child(Self::caption(format!(
                    "{}: {}",
                    t(K::UsageSpendP95FirstToken),
                    p95("p95FirstTokenMilliseconds")
                )))
                .child(Self::caption(format!(
                    "{}: {middle}",
                    t(K::UsageSpendMiddleHalfRate)
                )))
                .child(Self::caption(cached));
            let groups = array(details, "groups");
            if !groups.is_empty() {
                let mut g = div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(Self::caption(t(K::UsageSpendByModelEffort)));
                for group in groups {
                    let model = group
                        .get("model")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| t(K::UsageSpendUnknownModel));
                    let effort = group
                        .get("reasoningEffort")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| t(K::UsageSpendUnknownEffort));
                    g = g.child(Self::caption(format!(
                        "{model} / {effort}: {} {unit}",
                        rate(num(group, "outputTokensPerSecond"))
                    )));
                }
                body = body.child(g);
            }
            col = col.child(body);
        }
        col
    }
}

/// One token-mix value; a count from an incomplete scan is only a floor.
fn token_mix_text(contract: &Value, value: Option<f64>) -> String {
    let partial = contract
        .get("historyCoverageEstablished")
        .and_then(Value::as_bool)
        != Some(true);
    mark_lower_bound(format_compact(value), value.is_some() && partial)
}

/// Display names that two or more distinct project ids share. Rows that repeat one id do not count.
fn shared_project_names<'a>(rows: &[&'a Value]) -> HashSet<&'a str> {
    let mut ids_by_name: HashMap<&str, HashSet<&str>> = HashMap::new();
    for &row in rows {
        ids_by_name
            .entry(string(row, "displayName"))
            .or_default()
            .insert(string(row, "id"));
    }
    ids_by_name
        .into_iter()
        .filter(|(_, ids)| ids.len() > 1)
        .map(|(name, _)| name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_keeps_one_decimal_under_one_percent() {
        assert_eq!(share_text(0.3), "30%");
        assert_eq!(share_text(0.004), "0.4%");
        assert_eq!(share_text(0.0), "0%");
    }

    #[test]
    fn project_cost_marks_unknown_tokens() {
        let partial = serde_json::json!({"knownUsd": 12.75, "unknownTokens": 1200});
        let known = serde_json::json!({"knownUsd": 4.1, "unknownTokens": 0});
        assert_eq!(plain_usd(Some(&partial)), "~$12.75");
        assert_eq!(plain_usd(Some(&known)), "$4.10");
    }

    #[test]
    fn token_mix_lower_bound_marks_only_known_partial_values() {
        let partial = serde_json::json!({"historyCoverageEstablished": false});
        let complete = serde_json::json!({"historyCoverageEstablished": true});
        let missing = serde_json::json!({});
        assert_eq!(token_mix_text(&partial, Some(700.0)), "≥700");
        assert_eq!(token_mix_text(&partial, None), format_compact(None));
        assert_eq!(token_mix_text(&complete, Some(700.0)), "700");
        assert_eq!(token_mix_text(&missing, Some(700.0)), "≥700");
    }

    fn project(id: &str, name: &str, path: &str) -> Value {
        serde_json::json!({"id": id, "displayName": name, "path": path})
    }

    /// The per-row scan that shared_project_names replaces.
    fn shares_name_by_scan(rows: &[&Value], id: &str, name: &str) -> bool {
        rows.iter()
            .any(|o| string(o, "id") != id && string(o, "displayName") == name)
    }

    #[test]
    fn shared_names_unique_names_share_nothing() {
        let rows = [project("a", "Alpha", "/p/a"), project("b", "Beta", "/p/b")];
        let refs: Vec<&Value> = rows.iter().collect();
        let shared = shared_project_names(&refs);
        assert!(shared.is_empty());
        assert!(!shares_name_by_scan(&refs, "a", "Alpha"));
        assert!(!shares_name_by_scan(&refs, "b", "Beta"));
    }

    #[test]
    fn shared_names_two_ids_with_one_name_share() {
        let rows = [
            project("a", "Same", "/p/a"),
            project("b", "Same", "/p/b"),
            project("c", "Other", "/p/c"),
        ];
        let refs: Vec<&Value> = rows.iter().collect();
        let shared = shared_project_names(&refs);
        assert!(shared.contains("Same"));
        assert!(!shared.contains("Other"));
        assert!(shares_name_by_scan(&refs, "a", "Same"));
        assert!(shares_name_by_scan(&refs, "b", "Same"));
        assert!(!shares_name_by_scan(&refs, "c", "Other"));
    }

    #[test]
    fn shared_names_same_id_twice_does_not_share() {
        let rows = [project("a", "Same", "/p/a"), project("a", "Same", "/p/a")];
        let refs: Vec<&Value> = rows.iter().collect();
        assert!(shared_project_names(&refs).is_empty());
        assert!(!shares_name_by_scan(&refs, "a", "Same"));
    }

    #[test]
    fn shared_names_empty_names_follow_the_scan_rule() {
        let rows = [project("a", "", "/p/a"), project("b", "", "/p/b")];
        let refs: Vec<&Value> = rows.iter().collect();
        let shared = shared_project_names(&refs);
        assert!(shared.contains(""));
        assert!(shares_name_by_scan(&refs, "a", ""));
        assert!(shares_name_by_scan(&refs, "b", ""));
        let alone = [project("a", "", "/p/a")];
        let alone_refs: Vec<&Value> = alone.iter().collect();
        assert!(shared_project_names(&alone_refs).is_empty());
        assert!(!shares_name_by_scan(&alone_refs, "a", ""));
    }

    #[test]
    fn path_line_shows_exactly_when_the_scan_said_so() {
        let rows = [
            project("a", "Same", "/p/a"),
            project("b", "Same", "/p/b"),
            project("c", "Solo", "/p/c"),
        ];
        let refs: Vec<&Value> = rows.iter().collect();
        let shared = shared_project_names(&refs);
        for row in &refs {
            let id = string(row, "id");
            let name = string(row, "displayName");
            let expected = name == "Same";
            for hide in [false, true] {
                let shown_before = !hide && shares_name_by_scan(&refs, id, name);
                let shown_now = !hide && shared.contains(name);
                assert_eq!(shown_before, shown_now, "row {id} hide {hide}");
                assert_eq!(shown_now, !hide && expected, "row {id} hide {hide}");
            }
        }
    }
}
