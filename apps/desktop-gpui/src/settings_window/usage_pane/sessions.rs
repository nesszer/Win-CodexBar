//! The Sessions inspector (SessionInspector.tsx, lib/sessionInspector.ts)
//! and per-conversation tool activity (ToolActivity.tsx). Request details
//! and tool operations are read on demand off the UI thread, through the
//! same `codexbar::codex_workspaces` calls the Tauri commands make.

use crate::KeyboardFocus;
use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::{Rc, Weak};

use chrono::{DateTime, Local};
use codexbar::codex_workspaces::{
    CodexSessionToolActivity, CodexWorkspacesIndex, SessionDetailCheckpoint,
};
use gpui::{ElementId, FocusHandle, KeyDownEvent, Role, Stateful, canvas};

use super::breakdown::small_button;
use super::*;

/// TOOL_INITIAL_ROWS / TOOL_ROWS_STEP.
const TOOL_INITIAL_ROWS: usize = 8;
const TOOL_ROWS_STEP: usize = 20;
/// A session row and the gap under it.
const ROW_H: f32 = 39.0;
const ROW_GAP: f32 = 4.0;
/// Rows built past each edge of the viewport and around the focused row, so
/// scrolling and Tab always have a next row.
const OVERSCAN: usize = 10;
/// Rows built before the first layout reports where the list is.
const FIRST_DRAW_ROWS: usize = 40;
/// `calc(2.5ch + 10px)` at the 11px caption size.
const TOOL_INDENT: f32 = 27.3;
/// `--service-status-minor` (dark).
const ATTENTION: u32 = 0xffd60a;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SessionSort {
    #[default]
    Activity,
    Tokens,
    Cost,
}

impl SessionSort {
    fn id(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::Tokens => "tokens",
            Self::Cost => "cost",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ToolFilter {
    #[default]
    All,
    Attention,
    Slow,
}

pub enum Load {
    Loading,
    Loaded(Value),
    Error(String),
}

pub struct ToolState {
    open: bool,
    load: Option<Load>,
    filter: ToolFilter,
    visible: usize,
    generation: u64,
}

impl Default for ToolState {
    fn default() -> Self {
        Self {
            open: false,
            load: None,
            filter: ToolFilter::All,
            visible: TOOL_INITIAL_ROWS,
            generation: 0,
        }
    }
}

#[derive(Default)]
pub struct SessionsState {
    pub query: String,
    pub sort: SessionSort,
    pub ascending: bool,
    pub selected: Option<String>,
    /// Keyed by session id plus its checkpoint: a refreshed summary reads again.
    detail: Option<(String, Load)>,
    detail_generation: u64,
    turns_open: HashSet<String>,
    /// Keyed `insp:<id>` (inspector) or `proj:<id>` (Projects conversation row).
    tools: HashMap<String, ToolState>,
    order: RefCell<Option<OrderCache>>,
    /// Top of the list below the top of the unscrolled page viewport, from the last layout.
    list_top: Rc<Cell<Option<f32>>>,
    /// Focus of the rows built by the last draw, by session id.
    row_focus: RefCell<HashMap<String, FocusHandle>>,
}

/// The filtered, sorted rows for one summary and toolbar state.
struct OrderCache {
    data: Weak<Value>,
    query: String,
    sort: SessionSort,
    ascending: bool,
    rows: Rc<[usize]>,
}

impl SessionsState {
    /// `inspect` over `summary`, reused until the summary or the toolbar changes.
    fn ordered(&self, summary: &Rc<Value>, sessions: &[Value]) -> Rc<[usize]> {
        let mut cache = self.order.borrow_mut();
        if let Some(c) = cache.as_ref().filter(|c| {
            std::ptr::eq(c.data.as_ptr(), Rc::as_ptr(summary))
                && c.query == self.query
                && c.sort == self.sort
                && c.ascending == self.ascending
        }) {
            return c.rows.clone();
        }
        let rows: Rc<[usize]> = inspect(sessions, &self.query, self.sort, self.ascending).into();
        *cache = Some(OrderCache {
            data: Rc::downgrade(summary),
            query: self.query.clone(),
            sort: self.sort,
            ascending: self.ascending,
            rows: rows.clone(),
        });
        rows
    }
}

/// Rows that touch the viewport. `list_top` and `viewport_top` share one origin.
fn visible_range(
    list_top: f32,
    viewport_top: f32,
    viewport_height: f32,
    row_count: usize,
) -> Range<usize> {
    let pitch = ROW_H + ROW_GAP;
    let from = viewport_top - list_top;
    let to = from + viewport_height;
    // Row `i` covers `i * pitch .. i * pitch + ROW_H`; casts clamp negatives to 0.
    let start = (((from - ROW_H) / pitch).floor() + 1.0).max(0.0) as usize;
    let end = (to / pitch).ceil().max(0.0) as usize;
    let end = end.min(row_count);
    start.min(end)..end
}

/// The rows to build, as sorted ranges that don't touch: around the viewport,
/// around the focused row, and both ends, where Tab enters the list.
fn built_ranges(visible: Range<usize>, focused: Option<usize>, count: usize) -> Vec<Range<usize>> {
    let around = |r: Range<usize>| r.start.saturating_sub(OVERSCAN)..(r.end + OVERSCAN).min(count);
    let mut ranges = vec![
        0..count.min(1),
        around(visible),
        count.saturating_sub(1)..count,
    ];
    ranges.extend(focused.map(|i| around(i..i + 1)));
    ranges.retain(|r| r.start < r.end);
    ranges.sort_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match merged.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => merged.push(range),
        }
    }
    merged
}

// ── lib/sessionInspector.ts ───────────────────────────────────────────

fn matches(session: &Value, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty()
        || string(session, "displayTitle")
            .to_lowercase()
            .contains(&needle)
        || string(session, "id").to_lowercase().contains(&needle)
}

/// Known cost, or `None` when nothing in the session could be priced.
pub fn session_cost(session: &Value) -> Option<f64> {
    let est = session.get("costEstimate")?;
    let known = num(est, "knownUsd")?;
    if !known.is_finite() || known < 0.0 {
        return None;
    }
    if num(est, "unknownTokens").unwrap_or(0.0) > 0.0 && known == 0.0 {
        return None;
    }
    Some(known)
}

fn activity_time(session: &Value) -> Option<f64> {
    let raw = session.get("latestActivity")?.as_str()?;
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|t| t.timestamp_millis() as f64)
}

/// Missing values sort last in either direction.
fn compare_known(left: Option<f64>, right: Option<f64>, ascending: bool) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, _) => Ordering::Greater,
        (_, None) => Ordering::Less,
        (Some(l), Some(r)) if ascending => l.total_cmp(&r),
        (Some(l), Some(r)) => r.total_cmp(&l),
    }
}

/// Filter by `query`, then order; ties fall back to latest activity, then id.
/// Returns indices into `sessions`.
fn inspect(sessions: &[Value], query: &str, sort: SessionSort, ascending: bool) -> Vec<usize> {
    let mut rows: Vec<_> = sessions
        .iter()
        .enumerate()
        .filter(|(_, s)| matches(s, query))
        .map(|(index, s)| {
            let activity = activity_time(s);
            let primary = match sort {
                SessionSort::Tokens => s.get("totals").and_then(|t| num(t, "totalTokens")),
                SessionSort::Cost => session_cost(s),
                SessionSort::Activity => activity,
            };
            (primary, activity, string(s, "id"), index)
        })
        .collect();
    rows.sort_by(|l, r| {
        compare_known(l.0, r.0, ascending)
            .then_with(|| compare_known(l.1, r.1, false))
            .then_with(|| l.2.cmp(r.2))
    });
    rows.into_iter().map(|row| row.3).collect()
}

/// Sub-dollar amounts keep up to six decimals, as upstream does.
pub fn format_session_cost(cost: Option<f64>) -> String {
    let Some(cost) = cost.filter(|c| c.is_finite() && *c >= 0.0) else {
        return "—".into();
    };
    if cost == 0.0 || cost >= 1.0 {
        return format!("${cost:.2}");
    }
    const MINIMUM: f64 = 0.000001;
    let fixed = format!("{:.6}", cost.max(MINIMUM));
    let (int, frac) = fixed.split_once('.').unwrap_or((&fixed, ""));
    let mut frac = frac.trim_end_matches('0').to_string();
    while frac.len() < 2 {
        frac.push('0');
    }
    let text = format!("${int}.{frac}");
    if cost < MINIMUM {
        format!("<{text}")
    } else {
        text
    }
}

/// `"~"` when some tokens could not be priced but a cost is known.
fn summary_cost_text(session: &Value) -> String {
    let cost = session_cost(session);
    let unknown = session
        .get("costEstimate")
        .and_then(|e| num(e, "unknownTokens"))
        .unwrap_or(0.0);
    let partial = unknown > 0.0 && cost.is_some();
    format!(
        "{}{}",
        if partial { "~" } else { "" },
        format_session_cost(cost)
    )
}

/// `Date.toLocaleString()` in en-US: `12/18/2026, 1:38:21 AM`.
fn local_time(value: Option<&Value>) -> String {
    let Some(raw) = value.and_then(Value::as_str) else {
        return "—".into();
    };
    match DateTime::parse_from_rfc3339(raw) {
        Ok(t) => t
            .with_timezone(&Local)
            .format("%-m/%-d/%Y, %-I:%M:%S %p")
            .to_string(),
        Err(_) => raw.to_string(),
    }
}

fn compact(v: &Value, key: &str) -> String {
    format_compact(num(v, key))
}

// ── ToolActivity helpers ──────────────────────────────────────────────

fn kind_key(kind: &str) -> K {
    match kind {
        "mcp" => K::UsageSpendToolsKindMcp,
        "dynamic" => K::UsageSpendToolsKindDynamic,
        "fileChange" => K::UsageSpendToolsKindFileChange,
        "webSearch" => K::UsageSpendToolsKindWebSearch,
        "image" => K::UsageSpendToolsKindImage,
        "extensionItem" => K::UsageSpendToolsKindExtensionItem,
        _ => K::UsageSpendToolsKindCommand,
    }
}

fn outcome_key(outcome: &str) -> K {
    match outcome {
        "completed" => K::UsageSpendToolsOutcomeCompleted,
        "nonzeroExit" => K::UsageSpendToolsOutcomeNonzeroExit,
        "toolError" => K::UsageSpendToolsOutcomeToolError,
        "declined" => K::UsageSpendToolsOutcomeDeclined,
        _ => K::UsageSpendToolsOutcomeUnknown,
    }
}

fn filter_ops(ops: &[Value], filter: ToolFilter) -> Vec<&Value> {
    let flag = |op: &Value, key: &str| op.get(key).and_then(Value::as_bool) == Some(true);
    ops.iter()
        .filter(|op| match filter {
            ToolFilter::All => true,
            ToolFilter::Attention => flag(op, "needsAttention"),
            ToolFilter::Slow => flag(op, "isSlow"),
        })
        .collect()
}

fn tool_duration(ms: Option<f64>, lang: codexbar::settings::Language) -> String {
    match ms {
        None => "—".into(),
        Some(ms) if ms < 1000.0 => format_locale(
            lang,
            K::UsageSpendToolsMilliseconds,
            &[&format!("{}", ms.round() as i64)],
        ),
        Some(ms) => format!(
            "{:.1} {}",
            ms / 1000.0,
            get_text(lang, K::UsageSpendSeconds)
        ),
    }
}

/// `credential-btn--primary`.
fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    let label: SharedString = label.into();
    div()
        .id(id.into())
        .focus_ring(crate::theme::current().accent)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex_none()
        .h(px(27.0))
        .px(px(12.0))
        .rounded(px(6.0))
        .border_1()
        .border_color(gpui::rgba(0x0a84ff4d))
        .bg(gpui::rgba(0x0a84ff26))
        .hover(|s| {
            s.bg(gpui::rgba(0x0a84ff40))
                .text_color(rgb(crate::theme::current().text))
        })
        .flex()
        .items_center()
        .text_size(px(12.48))
        .font_weight(FontWeight(600.0))
        .text_color(rgb(crate::theme::current().accent))
        .child(label)
}

// ── Loading ───────────────────────────────────────────────────────────

/// Synthetic request details and tool activity for evals; never real data.
fn seed() -> Option<Value> {
    crate::read_env_file("CODEXBAR_SEED_SESSION_DETAILS_JSON")
        .and_then(|text| serde_json::from_str(&text).ok())
}

fn read_details(id: &str, checkpoint: Value, days: u32) -> Result<Value, String> {
    if let Some(seed) = seed() {
        if let Some(code) = seed
            .get("detailErrors")
            .and_then(|e| e.get(id))
            .and_then(Value::as_str)
        {
            return Err(code.to_string());
        }
        return array(&seed, "details")
            .iter()
            .find(|d| string(d, "sessionId") == id)
            .cloned()
            .ok_or_else(|| "unavailable".to_string());
    }
    let checkpoint: SessionDetailCheckpoint =
        serde_json::from_value(checkpoint).map_err(|_| "unavailable".to_string())?;
    let details = CodexWorkspacesIndex::new(days)
        .load_session_details(id, &checkpoint)
        .map_err(|e| e.code().to_string())?;
    serde_json::to_value(details).map_err(|_| "unavailable".to_string())
}

fn read_tools(id: &str, days: u32, hide: bool) -> Result<Value, String> {
    let mut activity = match seed() {
        Some(seed) => match array(&seed, "toolActivity")
            .iter()
            .find(|a| string(a, "sessionId") == id)
        {
            Some(found) => serde_json::from_value::<CodexSessionToolActivity>(found.clone())
                .map_err(|e| e.to_string())?,
            None => CodexSessionToolActivity {
                session_id: id.to_string(),
                operations: Vec::new(),
                ignored_record_count: 0,
                is_partial: false,
                redacted: false,
            },
        },
        None => CodexWorkspacesIndex::new(days)
            .load_session_tool_activity(id)
            .map_err(|e| e.to_string())?,
    };
    if hide {
        activity.redact_for_privacy();
    }
    serde_json::to_value(activity).map_err(|e| e.to_string())
}

impl SettingsView {
    fn spend_contract(&self) -> Option<&Value> {
        self.spend.summary.as_ref()?.get("contract")
    }

    fn history_days(&self) -> u32 {
        self.spend_contract()
            .and_then(|c| num(c, "historyDays"))
            .map(|d| d as u32)
            .unwrap_or(30)
    }

    /// Load request details for the selected session when it or its
    /// checkpoint changed. A newer selection drops older results.
    pub(super) fn sync_session_detail(&mut self, cx: &mut Context<Self>) {
        let state = &self.spend.sessions;
        let session = state.selected.as_ref().and_then(|id| {
            self.spend_contract()
                .map(|c| array(c, "conversations"))
                .and_then(|list| list.iter().find(|s| string(s, "id") == id))
        });
        let Some(session) = session else {
            self.spend.sessions.detail = None;
            return;
        };
        let id = string(session, "id").to_string();
        let checkpoint = serde_json::json!({
            "totals": session.get("totals"),
            "costEstimate": session.get("costEstimate"),
        });
        let key = format!("{id}|{checkpoint}");
        if state.detail.as_ref().is_some_and(|(k, _)| *k == key) {
            return;
        }
        let days = self.history_days();
        let state = &mut self.spend.sessions;
        state.detail_generation += 1;
        let generation = state.detail_generation;
        state.detail = Some((key, Load::Loading));
        let task = cx
            .background_executor()
            .spawn(async move { read_details(&id, checkpoint, days) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let state = &mut this.spend.sessions;
                if state.detail_generation != generation {
                    return;
                }
                if let Some((_, load)) = state.detail.as_mut() {
                    *load = match result {
                        Ok(v) => Load::Loaded(v),
                        Err(code) => Load::Error(code),
                    };
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_tools(&mut self, key: String, sid: String, cx: &mut Context<Self>) {
        let days = self.history_days();
        let hide = self.settings.hide_personal_info;
        let tool = self.spend.sessions.tools.entry(key.clone()).or_default();
        tool.generation += 1;
        let generation = tool.generation;
        tool.load = Some(Load::Loading);
        let task = cx
            .background_executor()
            .spawn(async move { read_tools(&sid, days, hide) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let Some(tool) = this.spend.sessions.tools.get_mut(&key) else {
                    return;
                };
                if tool.generation != generation {
                    return;
                }
                tool.load = Some(match result {
                    Ok(v) => Load::Loaded(v),
                    Err(e) => Load::Error(e),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn select_session(&mut self, id: String, cx: &mut Context<Self>) {
        let state = &mut self.spend.sessions;
        if state.selected.as_deref() != Some(&id) {
            // The React detail pane remounts per session: its disclosures
            // and tool activity start closed.
            state.turns_open.clear();
            state.tools.retain(|k, _| !k.starts_with("insp:"));
        }
        state.selected = Some(id);
        self.sync_session_detail(cx);
        cx.notify();
    }

    // ── Rendering ─────────────────────────────────────────────────────

    /// The Sessions view: toolbar, session list and detail pane.
    pub(super) fn sessions_view(
        &self,
        summary: &Rc<Value>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.lang();
        let t = |k| get_text(lang, k);
        let conversations = summary
            .get("contract")
            .map_or(&[][..], |c| array(c, "conversations"));
        if conversations.is_empty() {
            return Self::caption(t(K::UsageSpendNoSessions));
        }
        let state = &self.spend.sessions;
        let rows = state.ordered(summary, conversations);

        let sort_options = [
            (SessionSort::Activity, K::UsageSpendRecentActivity),
            (SessionSort::Tokens, K::UsageSpendColTokens),
            (SessionSort::Cost, K::UsageSpendColCost),
        ]
        .into_iter()
        .map(|(s, k)| (s.id().to_string(), SharedString::from(t(k))))
        .collect();
        let sort = self.select(
            "spend-session-sort",
            sort_options,
            state.sort.id(),
            |this, value, cx| {
                this.spend.sessions.sort = match value {
                    "tokens" => SessionSort::Tokens,
                    "cost" => SessionSort::Cost,
                    _ => SessionSort::Activity,
                };
                cx.notify();
            },
            cx,
        );
        let toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(self.session_search(cx))
            .child(
                div()
                    .flex_none()
                    .w(px(220.0))
                    .h(px(26.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(white(0.06))
                    .bg(white(0.03))
                    .text_size(px(13.12))
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(sort),
            )
            .child(
                small_button(
                    "spend-session-order",
                    t(if state.ascending {
                        K::UsageSpendAscending
                    } else {
                        K::UsageSpendDescending
                    }),
                )
                .on_press(cx.listener(|this, _, _, cx| {
                    this.spend.sessions.ascending = !this.spend.sessions.ascending;
                    cx.notify();
                })),
            );

        let mut list = div().relative().flex().flex_col().gap(px(ROW_GAP));
        if rows.is_empty() {
            list = list.child(Self::caption(t(K::UsageSpendNoMatchingSessions)));
        }
        let ranges = self.session_ranges(conversations, &rows, window);
        let mut focus = state.row_focus.borrow_mut();
        let mut kept = HashMap::new();
        let mut next = 0;
        for range in &ranges {
            list = list.children(Self::skipped_rows(range.start - next));
            next = range.end;
            for &index in &rows[range.clone()] {
                let session = &conversations[index];
                let id = string(session, "id");
                let handle = focus
                    .remove(id)
                    .unwrap_or_else(|| cx.focus_handle().tab_stop(true));
                list = list.child(self.session_row(session, &handle, cx));
                kept.insert(id.to_string(), handle);
            }
        }
        list = list
            .children(Self::skipped_rows(rows.len() - next))
            .child(self.list_probe(rows.len(), ranges));
        *focus = kept;
        drop(focus);

        let selected = state.selected.as_ref().and_then(|id| {
            conversations
                .iter()
                .find(|s| string(s, "id") == id.as_str())
        });
        let mut pane = div().pt(px(10.0)).pb(px(10.0)).px(px(12.0)).min_w(px(0.0));
        pane.style().flex_grow = Some(3.0);
        pane.style().flex_shrink = Some(1.0);
        pane = pane.flex_basis(px(0.0));
        pane = match selected {
            Some(session) => pane.child(self.session_detail(session, cx)),
            None => pane.child(Self::caption(t(K::UsageSpendSelectSession))),
        };
        let mut list_col = div().min_w(px(0.0)).child(list);
        list_col.style().flex_grow = Some(2.0);
        list_col.style().flex_shrink = Some(1.0);
        list_col = list_col.flex_basis(px(0.0));

        div()
            .mt(px(9.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(toolbar)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(12.0))
                    .child(list_col)
                    .child(pane),
            )
    }

    /// The rows this draw builds. A screen reader gets every row.
    fn session_ranges(
        &self,
        conversations: &[Value],
        rows: &[usize],
        window: &Window,
    ) -> Vec<Range<usize>> {
        if window.is_a11y_active() {
            return built_ranges(0..rows.len(), None, rows.len());
        }
        let state = &self.spend.sessions;
        let visible = match state.list_top.get() {
            Some(top) => visible_range(
                top,
                -f32::from(self.content_scroll.offset().y),
                f32::from(self.content_scroll.bounds().size.height),
                rows.len(),
            ),
            None => 0..rows.len().min(FIRST_DRAW_ROWS),
        };
        let focused = state
            .row_focus
            .borrow()
            .iter()
            .find(|(_, handle)| handle.is_focused(window))
            .and_then(|(id, _)| {
                rows.iter()
                    .position(|&i| string(&conversations[i], "id") == id)
            });
        built_ranges(visible, focused, rows.len())
    }

    /// Empty space as tall as `count` rows that aren't built.
    fn skipped_rows(count: usize) -> Option<Div> {
        (count > 0).then(|| {
            div()
                .flex_none()
                .h(px(count as f32 * (ROW_H + ROW_GAP) - ROW_GAP))
        })
    }

    /// Records where layout put the list, and asks for another frame when the
    /// viewport shows a row that wasn't built.
    fn list_probe(&self, count: usize, built: Vec<Range<usize>>) -> impl IntoElement {
        let list_top = self.spend.sessions.list_top.clone();
        let scroll = self.content_scroll.clone();
        canvas(
            move |bounds, window, _| {
                let page = scroll.bounds();
                let offset = f32::from(scroll.offset().y);
                let top = f32::from(bounds.origin.y - page.origin.y) - offset;
                list_top.set(Some(top));
                let visible = visible_range(top, -offset, f32::from(page.size.height), count);
                let covered = |r: &Range<usize>| r.start <= visible.start && visible.end <= r.end;
                if !visible.is_empty() && !built.iter().any(covered) {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    fn session_row(
        &self,
        session: &Value,
        focus: &FocusHandle,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let t = |k| get_text(self.lang(), k);
        let id = string(session, "id").to_string();
        let mut meta = format!(
            "{} {}",
            format_compact(session.get("totals").and_then(|v| num(v, "totalTokens"))),
            t(K::UsageSpendTokens)
        );
        if session.get("latestActivity").is_some_and(Value::is_string) {
            meta.push_str(&format!(" · {}", local_time(session.get("latestActivity"))));
        }
        let key = id.clone();
        div()
            .id(SharedString::from(format!("spend-session-{id}")))
            .track_focus(focus)
            .focus_ring(crate::theme::current().accent)
            .role(Role::Button)
            .aria_label(string(session, "displayTitle").to_string())
            .flex_none()
            .h(px(ROW_H))
            .flex()
            .items_center()
            .gap(px(12.0))
            .text_size(px(13.33))
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .pb(px(8.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .h(px(16.0))
                            .line_height(px(16.0))
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(string(session, "displayTitle").to_string()),
                    )
                    .child(
                        div()
                            .h(px(15.4))
                            .line_height(px(15.4))
                            .text_size(px(11.0))
                            .text_color(caption_color())
                            .truncate()
                            .child(meta),
                    ),
            )
            .child(div().flex_none().child(summary_cost_text(session)))
            .on_press(cx.listener(move |this, _, _, cx| this.select_session(key.clone(), cx)))
    }

    /// `provider-detail-field__input` with type-to-filter keys, like the
    /// sidebar search: Escape clears, Ctrl+V pastes one line.
    fn session_search(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let query = &self.spend.sessions.query;
        let placeholder = get_text(self.lang(), K::UsageSpendSearchSessions);
        div()
            .id("spend-session-search")
            .role(Role::TextInput)
            .aria_label(placeholder.clone())
            .track_focus(&self.spend_search_focus)
            .flex_1()
            .min_w(px(0.0))
            .h(px(29.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .border_1()
            .border_color(white(0.06))
            .bg(white(0.03))
            .focus(|s| s.border_color(rgb(crate::theme::current().accent)))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(12.48))
            .text_color(if query.is_empty() {
                white(0.35)
            } else {
                rgb(crate::theme::current().text).into()
            })
            .child(if query.is_empty() {
                placeholder
            } else {
                query.clone()
            })
            .on_press(cx.listener(|this, _, window, cx| {
                window.focus(&this.spend_search_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                let query = &mut this.spend.sessions.query;
                match k.key.as_str() {
                    "escape" => query.clear(),
                    "backspace" => {
                        query.pop();
                    }
                    "v" if k.modifiers.control => {
                        if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                            query.push_str(t.lines().next().unwrap_or(""));
                        }
                    }
                    _ => match &k.key_char {
                        Some(c) if !k.modifiers.control && !c.chars().any(char::is_control) => {
                            query.push_str(c)
                        }
                        _ => return,
                    },
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    /// SessionDetailPane.
    fn session_detail(&self, session: &Value, cx: &mut Context<Self>) -> Div {
        let lang = self.lang();
        let t = |k| get_text(lang, k);
        let id = string(session, "id").to_string();
        let null = Value::Null;
        let totals = session.get("totals").unwrap_or(&null);
        let mut sub: Vec<String> = Vec::new();
        if let Some(model) = session.get("topModel").and_then(Value::as_str)
            && !model.is_empty()
        {
            sub.push(model.to_string());
        }
        sub.push(local_time(session.get("latestActivity")));

        let metrics = [
            (K::UsageSpendTokenInput, compact(totals, "inputTokens")),
            (
                K::UsageSpendCachedInput,
                compact(totals, "cachedInputTokens"),
            ),
            (K::UsageSpendTokenOutput, compact(totals, "outputTokens")),
            (K::UsageSpendColTokens, compact(totals, "totalTokens")),
            (K::UsageSpendEstimatedSpend, summary_cost_text(session)),
        ];
        let mut mix = div().flex().flex_col().gap(px(12.0));
        for chunk in metrics.chunks(4) {
            let mut line = div().flex().items_start().gap(px(12.0));
            for i in 0..4 {
                let Some((key, value)) = chunk.get(i) else {
                    line = line.child(div().flex_1());
                    continue;
                };
                line = line.child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .line_height(px(15.0))
                                .text_size(px(12.0))
                                .text_color(rgb(crate::theme::current().text_2))
                                .child(t(*key)),
                        )
                        .child(
                            div()
                                .h(px(16.0))
                                .text_size(px(13.0))
                                .font_weight(FontWeight(600.0))
                                .child(value.clone()),
                        ),
                );
            }
            mix = mix.child(line);
        }

        let mut requests = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .mt(px(4.0))
                    .h(px(16.0))
                    .text_size(px(13.28))
                    .font_weight(FontWeight::BOLD)
                    .child(t(K::UsageSpendModelRequests)),
            )
            .child(Self::caption(t(K::UsageSpendTurnCaption)));
        requests = match self.spend.sessions.detail.as_ref().map(|(_, l)| l) {
            Some(Load::Loaded(details)) => {
                let turns = array(details, "turns");
                if turns.is_empty() {
                    requests.child(Self::caption(t(K::UsageSpendNoTurnRecords)))
                } else {
                    requests.child(self.turn_list(turns, cx))
                }
            }
            Some(Load::Error(code)) => {
                requests.child(Self::caption(t(if code == "limitExceeded" {
                    K::UsageSpendRequestDetailsLimit
                } else {
                    K::UsageSpendRequestDetailsUnavailable
                })))
            }
            _ => requests.child(Self::caption(t(K::UsageSpendLoading))),
        };

        div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight(600.0))
                            .child(string(session, "displayTitle").to_string()),
                    )
                    .child(Self::caption(sub.join(" · "))),
            )
            .child(mix)
            .child(Self::caption(t(K::UsageSpendCachedReasoningNote)))
            .child(requests)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(Self::caption(t(K::UsageSpendToolActivityNoCost)))
                    .child(self.tool_activity(&format!("insp:{id}"), &id, cx)),
            )
    }

    /// TurnList: one disclosure per turn, numbered over attributed turns.
    fn turn_list(&self, turns: &[Value], cx: &mut Context<Self>) -> Div {
        let lang = self.lang();
        let t = |k| get_text(lang, k);
        let mut col = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .text_size(px(11.0))
            .line_height(px(15.4))
            .text_color(caption_color());
        let mut number = 0;
        for turn in turns {
            let attributed = turn.get("turnId").is_some_and(Value::is_string);
            if attributed {
                number += 1;
            }
            let title = if attributed {
                format_locale(lang, K::UsageSpendTurnNumber, &[&number.to_string()])
            } else {
                t(K::UsageSpendUnattributedUsage)
            };
            let key = turn
                .get("turnId")
                .and_then(Value::as_str)
                .unwrap_or("unattributed")
                .to_string();
            let open = self.spend.sessions.turns_open.contains(&key);
            let mut rest = format!(
                " · {} {} · {} {} · {}",
                num(turn, "requestCount").unwrap_or(0.0),
                t(K::UsageSpendRequests),
                compact(turn, "totalTokens"),
                t(K::UsageSpendTokens),
                format_session_cost(num(turn, "costUsd")),
            );
            if turn.get("firstActivity").is_some_and(Value::is_string) {
                rest.push_str(&format!(" · {}", local_time(turn.get("firstActivity"))));
            }
            let toggle = key.clone();
            let mut item = div().flex().flex_col().child(
                div()
                    .id(SharedString::from(format!("spend-turn-{key}")))
                    .focus_ring(crate::theme::current().accent)
                    .role(Role::Button)
                    .aria_label(format!("{title}{rest}"))
                    .aria_expanded(open)
                    .flex()
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_none()
                            .w(px(11.0))
                            .child(if open { "▾" } else { "▸" }),
                    )
                    .child(div().flex_1().min_w(px(0.0)).child(
                        gpui::StyledText::new(format!("{title}{rest}")).with_highlights([(
                            0..title.len(),
                            gpui::HighlightStyle {
                                font_weight: Some(FontWeight::BOLD),
                                ..Default::default()
                            },
                        )]),
                    ))
                    .on_press(cx.listener(move |this, _, _, cx| {
                        breakdown::flip(&mut this.spend.sessions.turns_open, &toggle);
                        cx.notify();
                    })),
            );
            if open {
                let mut body = div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .pt(px(4.0))
                    .pb(px(4.0))
                    .pl(px(14.0))
                    .child(format!(
                        "{} {} · {} {} · {} {} · {} {}",
                        t(K::UsageSpendTokenInput),
                        compact(turn, "inputTokens"),
                        t(K::UsageSpendCachedInput),
                        compact(turn, "cachedInputTokens"),
                        t(K::UsageSpendTokenOutput),
                        compact(turn, "outputTokens"),
                        t(K::UsageSpendTokenReasoning),
                        compact(turn, "reasoningTokens"),
                    ));
                for (i, request) in array(turn, "requests").iter().enumerate() {
                    let label =
                        format_locale(lang, K::UsageSpendRequestNumber, &[&(i + 1).to_string()]);
                    let line = format!(
                        "{label} · {} · {} · {} / {} / {} · {}",
                        string(request, "modelName"),
                        local_time(request.get("timestamp")),
                        compact(request, "inputTokens"),
                        compact(request, "cachedInputTokens"),
                        compact(request, "outputTokens"),
                        format_session_cost(num(request, "costUsd")),
                    );
                    body = body.child(gpui::StyledText::new(line).with_highlights([(
                        0..label.len(),
                        gpui::HighlightStyle {
                            font_weight: Some(FontWeight::BOLD),
                            ..Default::default()
                        },
                    )]));
                }
                item = item.child(body);
            }
            col = col.child(item);
        }
        col
    }

    /// ToolActivity: a button that reads the operations on first open.
    pub(super) fn tool_activity(&self, key: &str, sid: &str, cx: &mut Context<Self>) -> Div {
        let lang = self.lang();
        let t = |k| get_text(lang, k);
        let tool = self.spend.sessions.tools.get(key);
        let (k, s) = (key.to_string(), sid.to_string());
        let mut col = div()
            .pl(px(TOOL_INDENT))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .text_size(px(11.0))
            .line_height(px(15.4))
            .text_color(caption_color())
            .child(
                div().flex().child(
                    small_button(
                        SharedString::from(format!("spend-tools-{key}")),
                        t(K::UsageSpendToolsTitle),
                    )
                    .text_color(rgb(crate::theme::current().text))
                    .aria_expanded(tool.is_some_and(|t| t.open))
                    .on_press(cx.listener(move |this, _, _, cx| {
                        let state = this.spend.sessions.tools.entry(k.clone()).or_default();
                        state.open = !state.open;
                        let load = state.open && matches!(state.load, None | Some(Load::Error(_)));
                        if load {
                            this.load_tools(k.clone(), s.clone(), cx);
                        }
                        cx.notify();
                    })),
                ),
            );
        let Some(tool) = tool.filter(|s| s.open) else {
            return col;
        };
        col = col.child(div().child(t(K::UsageSpendToolsScope)));
        match &tool.load {
            Some(Load::Loading) | None => {
                col = col.child(div().child(t(K::UsageSpendToolsLoading)));
            }
            Some(Load::Error(_)) => {
                col = col.child(div().child(t(K::UsageSpendToolsUnavailable)));
            }
            Some(Load::Loaded(activity)) => {
                col = self.loaded_activity(col, key, activity, tool, cx);
            }
        }
        if !matches!(tool.load, Some(Load::Loading) | None) {
            let (k, s) = (key.to_string(), sid.to_string());
            col =
                col.child(
                    div().flex().child(
                        small_button(
                            SharedString::from(format!("spend-tools-refresh-{key}")),
                            t(K::UsageSpendToolsRefresh),
                        )
                        .on_press(cx.listener(move |this, _, _, cx| {
                            this.load_tools(k.clone(), s.clone(), cx)
                        })),
                    ),
                );
        }
        col.child(div().child(t(K::UsageSpendToolsHelp)))
    }

    fn loaded_activity(
        &self,
        mut col: Div,
        key: &str,
        activity: &Value,
        tool: &ToolState,
        cx: &mut Context<Self>,
    ) -> Div {
        let lang = self.lang();
        let t = |k| get_text(lang, k);
        let flag = |v: &Value, k: &str| v.get(k).and_then(Value::as_bool) == Some(true);
        let redacted = flag(activity, "redacted");
        let ops = array(activity, "operations");
        if flag(activity, "isPartial") {
            col = col.child(div().child(t(K::UsageSpendToolsPartial)));
        }
        if redacted {
            col = col.child(div().child(t(K::UsageSpendToolsHidden)));
        }
        if ops.is_empty() {
            return col.child(div().child(t(K::UsageSpendToolsEmpty)));
        }
        let label = |op: &Value| {
            let kind = string(op, "kind");
            let kind_text = t(kind_key(kind));
            if redacted || string(op, "name") == kind {
                kind_text
            } else {
                format!("{kind_text} · {}", string(op, "name"))
            }
        };
        let attention = ops.iter().filter(|o| flag(o, "needsAttention")).count();
        let timed = ops
            .iter()
            .filter(|o| num(o, "durationMilliseconds").is_some())
            .count();
        col = col.child(div().child(format!(
            "{}: {} · {}: {} · {}: {} / {}",
            t(K::UsageSpendToolsOperations),
            ops.len(),
            t(K::UsageSpendToolsAttention),
            attention,
            t(K::UsageSpendToolsTimed),
            timed,
            ops.len()
        )));
        let longest = ops
            .iter()
            .filter(|o| string(o, "timing") == "native")
            .filter_map(|o| num(o, "durationMilliseconds").map(|d| (d, o)))
            .fold(None::<(f64, &Value)>, |best, (d, o)| match best {
                Some((b, _)) if b >= d => best,
                _ => Some((d, o)),
            });
        if let Some((ms, op)) = longest {
            let name = if redacted || string(op, "name") == string(op, "kind") {
                t(kind_key(string(op, "kind")))
            } else {
                string(op, "name").to_string()
            };
            col = col.child(div().child(format!(
                "{}: {} · {name}",
                t(K::UsageSpendToolsLongest),
                tool_duration(Some(ms), lang)
            )));
        }

        let mut filters = div().flex().gap(px(4.0));
        for (filter, fkey) in [
            (ToolFilter::All, K::UsageSpendToolsFilterAll),
            (ToolFilter::Attention, K::UsageSpendToolsFilterAttention),
            (ToolFilter::Slow, K::UsageSpendToolsFilterSlow),
        ] {
            let id = SharedString::from(format!("spend-tools-filter-{key}-{filter:?}"));
            let button = if filter == tool.filter {
                primary_button(id, t(fkey))
            } else {
                small_button(id, t(fkey))
            };
            let k = key.to_string();
            let selected = filter == tool.filter;
            filters = filters.child(
                button
                    .focus_ring(crate::theme::current().accent)
                    .role(Role::Tab)
                    .aria_selected(selected)
                    .on_press(cx.listener(move |this, _, _, cx| {
                        if let Some(state) = this.spend.sessions.tools.get_mut(&k) {
                            state.filter = filter;
                            state.visible = TOOL_INITIAL_ROWS;
                        }
                        cx.notify();
                    })),
            );
        }
        col = col.child(filters);

        let filtered = filter_ops(ops, tool.filter);
        if filtered.is_empty() {
            col = col.child(div().child(t(K::UsageSpendToolsNoMatches)));
        } else {
            let mut list = div().flex().flex_col().gap(px(4.0));
            for op in filtered.iter().take(tool.visible) {
                let outcome_text = t(outcome_key(string(op, "outcome")));
                let outcome = match op.get("exitCode").and_then(Value::as_i64) {
                    Some(code) if string(op, "outcome") != "completed" => format!(
                        "{outcome_text} · {}",
                        format_locale(lang, K::UsageSpendToolsExit, &[&code.to_string()])
                    ),
                    _ => outcome_text,
                };
                let ms = num(op, "durationMilliseconds");
                let duration = if string(op, "timing") == "recordedInterval" {
                    format!(
                        "{} ({})",
                        tool_duration(ms, lang),
                        t(K::UsageSpendToolsInterval)
                    )
                } else {
                    tool_duration(ms, lang)
                };
                let mut row = div().flex().flex_col().gap(px(2.0)).pl(px(6.0)).child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(8.0))
                        .child(div().flex_1().min_w(px(0.0)).truncate().child(label(op)))
                        .child(div().flex_none().child(duration)),
                );
                if flag(op, "needsAttention") {
                    row = row.border_l_2().border_color(rgb(ATTENTION));
                }
                if let Some(preview) = op.get("preview").and_then(Value::as_str)
                    && !redacted
                    && !preview.is_empty()
                {
                    row = row.child(
                        div()
                            .h(px(15.4))
                            .font_family("Consolas")
                            .truncate()
                            .child(preview.to_string()),
                    );
                }
                row = row.child(
                    div().child(format!("{} · {outcome}", local_time(op.get("completedAt")))),
                );
                list = list.child(row);
            }
            col = col.child(list);
        }
        if filtered.len() > tool.visible {
            let k = key.to_string();
            col = col.child(
                div().flex().child(
                    small_button(
                        SharedString::from(format!("spend-tools-more-{key}")),
                        format!(
                            "{} ({})",
                            t(K::UsageSpendToolsMore),
                            filtered.len() - tool.visible
                        ),
                    )
                    .on_press(cx.listener(move |this, _, _, cx| {
                        if let Some(state) = this.spend.sessions.tools.get_mut(&k) {
                            state.visible += TOOL_ROWS_STEP;
                        }
                        cx.notify();
                    })),
                ),
            );
        }
        col
    }
}

#[cfg(test)]
impl SettingsView {
    pub(crate) fn show_sessions_for_test(&mut self, query: &str, cx: &mut Context<Self>) {
        self.spend.view = SpendView::Sessions;
        self.spend.sessions.query = query.to_string();
        cx.notify();
    }

    pub(crate) fn set_sessions_sort_for_test(
        &mut self,
        sort: &str,
        ascending: bool,
        cx: &mut Context<Self>,
    ) {
        self.spend.sessions.sort = match sort {
            "activity" => SessionSort::Activity,
            "tokens" => SessionSort::Tokens,
            "cost" => SessionSort::Cost,
            other => panic!("unknown session sort {other}"),
        };
        self.spend.sessions.ascending = ascending;
        cx.notify();
    }

    /// Scrolls the page to `fraction` of its height.
    pub(crate) fn scroll_page_for_test(&self, fraction: f32) {
        let max = self.content_scroll.max_offset();
        self.content_scroll
            .set_offset(gpui::point(px(0.0), -max.y * fraction));
    }

    pub(crate) fn page_height_for_test(&self) -> f32 {
        f32::from(self.content_scroll.max_offset().y)
    }

    /// Ids of the rows the last draw built.
    pub(crate) fn built_sessions_for_test(&self) -> HashSet<String> {
        self.spend
            .sessions
            .row_focus
            .borrow()
            .keys()
            .cloned()
            .collect()
    }

    pub(crate) fn focused_session_for_test(&self, window: &Window) -> Option<String> {
        let rows = self.spend.sessions.row_focus.borrow();
        let row = rows.iter().find(|(_, handle)| handle.is_focused(window));
        row.map(|(id, _)| id.clone())
    }

    pub(crate) fn selected_session_for_test(&self) -> Option<String> {
        self.spend.sessions.selected.clone()
    }

    /// Positions of the rows at least partly inside the viewport.
    pub(crate) fn sessions_on_screen_for_test(&self, count: usize) -> Vec<usize> {
        let page = self.content_scroll.bounds();
        (0..count)
            .filter(|&position| {
                let top = self.session_row_point_for_test(position).y - px(10.0);
                top + px(ROW_H) > page.top() && top < page.bottom()
            })
            .collect()
    }

    /// Positions of the rows whose click point is inside the viewport.
    pub(crate) fn sessions_clickable_for_test(&self, count: usize) -> Vec<usize> {
        let page = self.content_scroll.bounds();
        (0..count)
            .filter(|&position| {
                let y = self.session_row_point_for_test(position).y;
                y > page.top() && y < page.bottom()
            })
            .collect()
    }

    /// Window position inside the row at `position` in the sorted list.
    pub(crate) fn session_row_point_for_test(&self, position: usize) -> gpui::Point<gpui::Pixels> {
        let page = self.content_scroll.bounds();
        let top = self
            .spend
            .sessions
            .list_top
            .get()
            .expect("the list was drawn");
        let y = top + position as f32 * (ROW_H + ROW_GAP) + 10.0;
        page.origin + gpui::point(px(60.0), px(y) + self.content_scroll.offset().y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn session(
        id: &str,
        title: &str,
        at: Option<&str>,
        tokens: f64,
        usd: f64,
        unknown: f64,
    ) -> Value {
        json!({
            "id": id, "displayTitle": title, "latestActivity": at,
            "totals": { "totalTokens": tokens },
            "costEstimate": { "knownUsd": usd, "unknownTokens": unknown },
        })
    }

    fn sorted_ids<'a>(
        list: &'a [Value],
        query: &str,
        sort: SessionSort,
        ascending: bool,
    ) -> Vec<&'a str> {
        inspect(list, query, sort, ascending)
            .into_iter()
            .map(|i| string(&list[i], "id"))
            .collect()
    }

    #[test]
    fn search_matches_title_or_id_and_sorts_missing_last() {
        let list = vec![
            session(
                "a-001",
                "Port the inspector",
                Some("2026-12-17T10:00:00Z"),
                10.0,
                0.5,
                0.0,
            ),
            session(
                "b-002",
                "Review the parser",
                Some("2026-12-17T12:00:00Z"),
                30.0,
                2.0,
                0.0,
            ),
            session("c-003", "Index rollouts", None, 20.0, 0.0, 50.0),
        ];
        assert_eq!(
            sorted_ids(&list, "PARSER", SessionSort::Activity, false),
            ["b-002"]
        );
        assert_eq!(
            sorted_ids(&list, "001", SessionSort::Activity, false),
            ["a-001"]
        );
        assert_eq!(
            sorted_ids(&list, "", SessionSort::Activity, false),
            ["b-002", "a-001", "c-003"]
        );
        assert_eq!(
            sorted_ids(&list, "", SessionSort::Activity, true),
            ["a-001", "b-002", "c-003"]
        );
        // c-003 has only unknown tokens: no cost, so last both ways.
        assert_eq!(
            sorted_ids(&list, "", SessionSort::Cost, true),
            ["a-001", "b-002", "c-003"]
        );
        assert_eq!(
            sorted_ids(&list, "", SessionSort::Tokens, false),
            ["b-002", "c-003", "a-001"]
        );
    }

    #[test]
    fn cached_order_follows_the_toolbar_and_new_data() {
        let at = |h| format!("2026-12-17T{h:02}:00:00Z");
        let summary = |shift: u32| {
            let list: Vec<Value> = (0..24)
                .map(|i| {
                    let time = (i % 5 != 0).then(|| at((i + shift) % 3));
                    let unknown = if i % 4 == 0 { 9.0 } else { 0.0 };
                    let usd = if i % 4 == 0 { 0.0 } else { f64::from(i % 3) };
                    let title = if i % 2 == 0 { "Even" } else { "Odd" };
                    let tokens = f64::from((i + shift) % 4);
                    session(
                        &format!("s-{i:02}"),
                        title,
                        time.as_deref(),
                        tokens,
                        usd,
                        unknown,
                    )
                })
                .collect();
            Rc::new(json!({ "list": list }))
        };
        let mut state = SessionsState::default();
        for data in [summary(0), summary(1)] {
            let list = array(&data, "list");
            for sort in [
                SessionSort::Activity,
                SessionSort::Tokens,
                SessionSort::Cost,
            ] {
                for ascending in [false, true] {
                    for query in ["", "even", "s-1", "nothing"] {
                        state.query = query.to_string();
                        (state.sort, state.ascending) = (sort, ascending);
                        let first = state.ordered(&data, list);
                        assert_eq!(first[..], inspect(list, query, sort, ascending)[..]);
                        assert!(Rc::ptr_eq(&first, &state.ordered(&data, list)));
                    }
                }
            }
        }
    }

    #[test]
    fn visible_range_covers_only_rows_on_screen() {
        // Rows sit at 100, 143, 186, ... and are 39 px tall.
        for (top, height, count, expected) in [
            (0.0, 600.0, 0, 0..0),
            (0.0, 600.0, 1, 0..1),
            (0.0, 100.0, 9, 0..0),
            (0.0, 101.0, 9, 0..1),
            (138.0, 5.0, 9, 0..1),
            (139.0, 4.0, 9, 1..1),
            (139.0, 5.0, 9, 1..2),
            (150.0, 100.0, 9, 1..4),
            (440.0, 60.0, 9, 8..9),
            (483.0, 600.0, 9, 9..9),
            (5000.0, 600.0, 9, 9..9),
            (0.0, 5000.0, 9, 0..9),
        ] {
            assert_eq!(
                visible_range(100.0, top, height, count),
                expected,
                "top {top}, height {height}, {count} rows"
            );
        }
    }

    #[test]
    fn built_ranges_keep_the_ends_and_the_focused_row() {
        assert!(built_ranges(0..0, None, 0).is_empty());
        assert_eq!(built_ranges(0..1, Some(0), 1), vec![0..1]);
        assert_eq!(built_ranges(0..15, None, 1000), [0..25, 999..1000]);
        assert_eq!(built_ranges(980..995, None, 1000), [0..1, 970..1000]);
        assert_eq!(
            built_ranges(500..515, Some(30), 1000),
            [0..1, 20..41, 490..525, 999..1000]
        );
        assert_eq!(
            built_ranges(500..515, Some(530), 1000),
            [0..1, 490..541, 999..1000]
        );
    }

    #[test]
    fn session_cost_keeps_six_decimals_under_a_dollar() {
        assert_eq!(format_session_cost(Some(0.4213)), "$0.4213");
        assert_eq!(format_session_cost(Some(0.1)), "$0.10");
        assert_eq!(format_session_cost(Some(1.2)), "$1.20");
        assert_eq!(format_session_cost(Some(0.0)), "$0.00");
        assert_eq!(format_session_cost(Some(0.0000001)), "<$0.000001");
        assert_eq!(format_session_cost(None), "—");
        let partial = session("p", "P", None, 1.0, 0.25, 10.0);
        assert_eq!(summary_cost_text(&partial), "~$0.25");
    }

    #[test]
    fn tool_filters_and_durations() {
        let ops = vec![
            json!({ "needsAttention": true, "isSlow": false }),
            json!({ "needsAttention": false, "isSlow": true }),
        ];
        assert_eq!(filter_ops(&ops, ToolFilter::All).len(), 2);
        assert_eq!(filter_ops(&ops, ToolFilter::Attention).len(), 1);
        assert_eq!(filter_ops(&ops, ToolFilter::Slow).len(), 1);
        let en = codexbar::settings::Language::English;
        assert_eq!(tool_duration(Some(95.0), en), "95 ms");
        assert_eq!(tool_duration(Some(48_200.0), en), "48.2 s");
        assert_eq!(tool_duration(None, en), "—");
    }
}
