//! Sessions: the conversation list on the Usage & Spend page, ported from
//! apps/desktop-gpui/src/settings_window/usage_pane/sessions.rs. The turn list and tool
//! activity need async detail loading and are not ported yet.

use std::cmp::Ordering;

use chrono::{DateTime, Local};
use codexbar::locale::LocaleKey as K;
use rune::edit::TextEdit;
use rune::tok::TextStyle;
use rune::{Color, Cx, El, Tx, col, el, row, text};
use rune_kit::{Kit, TextInput};
use serde_json::Value;

use crate::settings::{SettingsWin, ui};

use super::data::{array, format_compact, load_summary as load_data_summary, num, string};

/// Session list state. Session-only: nothing here is saved to settings.
#[derive(Default)]
pub struct State {
    pub query: TextEdit,
    pub sort: SessionSort,
    pub ascending: bool,
    pub selected: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

    fn from_id(id: &str) -> Self {
        match id {
            "tokens" => Self::Tokens,
            "cost" => Self::Cost,
            _ => Self::Activity,
        }
    }
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    let summary = load_summary(s);
    let null = Value::Null;
    let contract = summary.get("contract").unwrap_or(&null);
    let conversations = array(contract, "conversations");
    let page = col().key("usage-sessions").gap(10.0);
    if conversations.is_empty() {
        return page.child(ui::note(&s.t(K::UsageSpendNoSessions)));
    }
    let state = &s.panes.usage_spend.sessions;
    let rows = inspect(
        conversations,
        &state.query.display_plain(),
        state.sort,
        state.ascending,
    );

    let sort_options = vec![
        (
            SessionSort::Activity.id().to_owned(),
            s.t(K::UsageSpendRecentActivity),
        ),
        (
            SessionSort::Tokens.id().to_owned(),
            s.t(K::UsageSpendColTokens),
        ),
        (SessionSort::Cost.id().to_owned(), s.t(K::UsageSpendColCost)),
    ];
    let order_label = s.t(if state.ascending {
        K::UsageSpendAscending
    } else {
        K::UsageSpendDescending
    });
    let placeholder = s.t(K::UsageSpendSearchSessions);
    let toolbar = row()
        .key("usage-sessions-toolbar")
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .child(
            TextInput::new(&TextEdit::new(state.query.display_plain()))
                .placeholder(&placeholder)
                .width(Some(220.0))
                .read_only(false)
                .on_edit(|s: &mut SettingsWin| &mut s.panes.usage_spend.sessions.query)
                .build(k),
        )
        .child(ui::select(
            k,
            layer,
            "spend-session-sort",
            &sort_options,
            state.sort.id(),
            set_sort,
        ))
        .child(ui::button(
            "spend-session-order",
            &order_label,
            false,
            toggle_order,
        ));

    let mut list = col().key("usage-session-list").gap(4.0).grow(2.0);
    if rows.is_empty() {
        list = list.child(ui::note(&s.t(K::UsageSpendNoMatchingSessions)));
    }
    for session in &rows {
        list = list.child(session_row(s, session, state.selected.as_deref()));
    }

    let detail = match state
        .selected
        .as_deref()
        .and_then(|id| conversations.iter().find(|c| string(c, "id") == id))
    {
        Some(session) => session_detail(s, session),
        None => ui::note(&s.t(K::UsageSpendSelectSession)),
    };
    let pane = col().key("usage-session-detail").grow(3.0).child(detail);

    page.child(toolbar).child(
        row()
            .key("usage-sessions-body")
            .gap(12.0)
            .child(list)
            .child(pane),
    )
}

fn load_summary(s: &SettingsWin) -> Value {
    s.panes
        .usage_spend
        .overview
        .summary
        .clone()
        .unwrap_or_else(load_data_summary)
}

fn set_sort(s: &mut SettingsWin, id: &str) {
    s.panes.usage_spend.sessions.sort = SessionSort::from_id(id);
}

fn toggle_order(s: &mut SettingsWin, _tx: &mut Tx) {
    let state = &mut s.panes.usage_spend.sessions;
    state.ascending = !state.ascending;
}

fn session_row(s: &SettingsWin, session: &Value, selected: Option<&str>) -> El {
    let p = ui::pal();
    let id = string(session, "id").to_owned();
    let title = string(session, "displayTitle").to_owned();
    let mut meta = format!(
        "{} {}",
        format_compact(session.get("totals").and_then(|t| num(t, "totalTokens"))),
        s.t(K::UsageSpendTokens)
    );
    if session.get("latestActivity").is_some_and(Value::is_string) {
        meta.push_str(&format!(
            " \u{b7} {}",
            local_time(session.get("latestActivity"))
        ));
    }
    let cost = summary_cost_text(session);
    let is_selected = selected == Some(id.as_str());
    let key = format!("spend-session-{id}");
    let select_id = id.clone();
    el().key(key)
        .role("button")
        .label(&title)
        .focusable(true)
        .px(8.0)
        .py(6.0)
        .radius(6.0)
        .fill(if is_selected {
            ui::tint(0.10)
        } else {
            ui::tint(0.0)
        })
        .hover(ui::tint(0.08))
        .on_press(move |s: &mut SettingsWin| {
            s.panes.usage_spend.sessions.selected = Some(select_id.clone());
        })
        .child(
            row()
                .gap(12.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .gap(2.0)
                        .child(words(&title, 13.0, 600.0, p.text))
                        .child(words(&meta, 11.0, 400.0, p.text_2)),
                )
                .child(words(&cost, 13.0, 400.0, p.text)),
        )
}

fn session_detail(s: &SettingsWin, session: &Value) -> El {
    let p = ui::pal();
    let null = Value::Null;
    let totals = session.get("totals").unwrap_or(&null);
    let mut sub: Vec<String> = Vec::new();
    if let Some(model) = session.get("topModel").and_then(Value::as_str) {
        if !model.is_empty() {
            sub.push(model.to_owned());
        }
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
    let mut mix = col().key("usage-session-metrics").gap(12.0);
    for chunk in metrics.chunks(4) {
        let mut line = row().gap(12.0);
        for (key, value) in chunk {
            line = line.child(
                col()
                    .grow(1.0)
                    .gap(2.0)
                    .child(words(&s.t(*key), 12.0, 400.0, p.text_2))
                    .child(words(value, 13.0, 600.0, p.text)),
            );
        }
        for _ in chunk.len()..4 {
            line = line.child(el().grow(1.0));
        }
        mix = mix.child(line);
    }
    col()
        .key("usage-session-detail-body")
        .gap(10.0)
        .child(words(
            &string(session, "displayTitle").to_owned(),
            14.0,
            700.0,
            p.text,
        ))
        .child(words(&sub.join(" \u{b7} "), 12.0, 400.0, p.text_2))
        .child(mix)
        .child(ui::note(&s.t(K::UsageSpendCachedReasoningNote)))
}

fn words(value: &str, size: f32, weight: f32, color: Color) -> El {
    text(value).font(TextStyle::new(size, weight)).color(color)
}

fn compact(v: &Value, key: &str) -> String {
    format_compact(num(v, key))
}

fn matches(session: &Value, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty()
        || string(session, "displayTitle")
            .to_lowercase()
            .contains(&needle)
        || string(session, "id").to_lowercase().contains(&needle)
}

/// Known cost, or `None` when nothing in the session could be priced.
fn session_cost(session: &Value) -> Option<f64> {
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
fn inspect<'a>(
    sessions: &'a [Value],
    query: &str,
    sort: SessionSort,
    ascending: bool,
) -> Vec<&'a Value> {
    let mut rows: Vec<&Value> = sessions.iter().filter(|s| matches(s, query)).collect();
    rows.sort_by(|l, r| {
        let primary = match sort {
            SessionSort::Tokens => compare_known(
                l.get("totals").and_then(|t| num(t, "totalTokens")),
                r.get("totals").and_then(|t| num(t, "totalTokens")),
                ascending,
            ),
            SessionSort::Cost => compare_known(session_cost(l), session_cost(r), ascending),
            SessionSort::Activity => compare_known(activity_time(l), activity_time(r), ascending),
        };
        primary
            .then_with(|| compare_known(activity_time(l), activity_time(r), false))
            .then_with(|| string(l, "id").cmp(string(r, "id")))
    });
    rows
}

/// Sub-dollar amounts keep up to six decimals, as upstream does.
fn format_session_cost(cost: Option<f64>) -> String {
    let Some(cost) = cost.filter(|c| c.is_finite() && *c >= 0.0) else {
        return "\u{2014}".into();
    };
    if cost == 0.0 || cost >= 1.0 {
        return format!("\u{24}{cost:.2}");
    }
    const MINIMUM: f64 = 0.000001;
    let fixed = format!("{:.6}", cost.max(MINIMUM));
    let (int, frac) = fixed.split_once('.').unwrap_or((&fixed, ""));
    let mut frac = frac.trim_end_matches('0').to_string();
    while frac.len() < 2 {
        frac.push('0');
    }
    let text = format!("\u{24}{int}.{frac}");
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
        return "\u{2014}".into();
    };
    match DateTime::parse_from_rfc3339(raw) {
        Ok(t) => t
            .with_timezone(&Local)
            .format("%-m/%-d/%Y, %-I:%M:%S %p")
            .to_string(),
        Err(_) => raw.to_owned(),
    }
}
