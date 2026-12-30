//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageSection.tsx (174 lines).
//! Ported: the usage bars in order (session, weekly, model-specific, tertiary, extras) with percent, reset, meta and detail text,
//! the pace tick, workday markers, Blocked and Info rows, the Exhausted label, the hidden-item filter (keys or window titles in
//! the provider's hidden list), the usage inventory with its expiry, the Claude plan note, and the display-detail groups
//! (consecutive rows by section title, 24 rows per section, progress bar when the seed has used and total).
//! Detail fields come from model.rs provider_detail (the last fetch, or the seed file).

use super::usage_items::{hide_emails_in_title, redact_emails_in_text, usage_window_hidden};
use super::*;
use crate::model::{
    Display, DisplayDetail, Expiry, Lane, PlanNote, Row, RowKind, balance_row, claude_plan_note,
    expiry, provider_detail, row,
};
use crate::white;
use codexbar::locale::provider_text::localize_provider_text;
use codexbar::locale::window_labels::localize_window_label;
use gpui::{FontWeight, Hsla, relative, rgba};

const USAGE_LINE_H: f32 = 13.0;
const USAGE_DEFICIT: u32 = 0xff3b30;
const USAGE_RESERVE: u32 = 0x34c759;

fn usage_small(text: String) -> Div {
    div()
        .h(px(USAGE_LINE_H))
        .text_size(px(10.0))
        .line_height(px(USAGE_LINE_H))
        .text_color(rgb(crate::theme::current().text_2))
        .child(text)
}

fn usage_title(text: String) -> Div {
    div()
        .h(px(16.0))
        .text_size(px(13.0))
        .line_height(px(16.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(crate::theme::current().text))
        .child(text)
}

/// Tauri hidden-item key for a window: the Model-specific label first, then the lane.
fn usage_key(label: &str, lane: Lane, extra_id: Option<&str>) -> String {
    if label == "Model-specific" {
        return "model-specific".into();
    }
    match lane {
        Lane::Primary => "primary".into(),
        Lane::Secondary => "secondary".into(),
        Lane::Tertiary => "tertiary".into(),
        Lane::Extra => format!("extra-{}", extra_id.unwrap_or_default()),
    }
}

/// Display order: session, weekly, model-specific, tertiary, extras.
fn usage_rank(key: &str) -> u8 {
    match key {
        "primary" => 0,
        "secondary" => 1,
        "model-specific" => 2,
        "tertiary" => 3,
        _ => 4,
    }
}

/// Progress bar with the workday ticks, non-workday gaps and the pace tick (mirrors main.rs `bar`).
fn usage_bar(r: &Row) -> Div {
    let h = 8.0;
    let radius = h / 2.0;
    let frac = |pct: f64| (pct as f32 / 100.0).clamp(0.0, 1.0);
    let strip = |pct: f64, w: f32, c: Hsla| {
        div()
            .absolute()
            .top_0()
            .left(relative(frac(pct)))
            .ml(px(-w / 2.0))
            .w(px(w))
            .h(px(h))
            .bg(c)
    };
    let fill = if r.exhausted {
        crate::theme::current().error_row
    } else {
        crate::theme::current().accent
    };
    let gap: Hsla = rgba((crate::theme::current().bg << 8) | 0xe6).into();
    let mut bar = div()
        .relative()
        .w_full()
        .h(px(h))
        .child(
            div()
                .absolute()
                .size_full()
                .rounded(px(radius))
                .bg(white(0.1)),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(relative(frac(r.fill)))
                .rounded(px(radius))
                .bg(rgb(fill)),
        );
    for m in r.markers.iter().filter(|m| !m.workday) {
        bar = bar.child(strip(m.percent, 5.0, gap));
    }
    if let Some(p) = r.pace_percent {
        bar = bar.child(strip(p, 6.0, gap));
    }
    let (tick_w, tick_a) = if r.high_contrast_ticks {
        (2.0, 0xd9)
    } else {
        (1.0, 0x4d)
    };
    for m in r.markers.iter().filter(|m| m.workday) {
        bar = bar.child(strip(
            m.percent,
            tick_w,
            rgba((crate::theme::current().text << 8) | tick_a).into(),
        ));
    }
    if let Some(p) = r.pace_percent {
        let c = if r.pace_deficit {
            USAGE_DEFICIT
        } else {
            USAGE_RESERVE
        };
        bar = bar.child(strip(p, 2.0, rgb(c).into()));
    }
    bar
}

/// One window row, the modern layout of main.rs `metric`.
fn usage_row(r: &Row, lang: codexbar::settings::Language) -> Div {
    let col = div().flex().flex_col().gap(px(6.0));
    match &r.kind {
        RowKind::Blocked => {
            return col
                .child(usage_title(r.label.clone()))
                .child(usage_small(get_text(lang, K::PanelBlockedByMonthlyLimit)));
        }
        RowKind::Info { primary, secondary } => {
            return col.child(usage_title(r.label.clone())).child(
                div()
                    .h(px(USAGE_LINE_H))
                    .flex()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        usage_small(primary.clone()).text_color(rgb(crate::theme::current().text)),
                    )
                    .children(secondary.clone().map(usage_small)),
            );
        }
        RowKind::Detail { .. } => return col,
        RowKind::Metric => {}
    }
    let head = (r.percent_text.is_some() || r.reset_text.is_some()).then(|| {
        div()
            .h(px(USAGE_LINE_H))
            .flex()
            .justify_between()
            .gap(px(8.0))
            .children(
                r.percent_text
                    .clone()
                    .map(|p| usage_small(p).text_color(rgb(crate::theme::current().text))),
            )
            .children(r.reset_text.clone().map(usage_small))
    });
    col.child(usage_title(r.label.clone()))
        .child(usage_bar(r))
        .children(head)
        .children(r.meta_text.clone().map(usage_small))
        .children(r.detail_text.clone().map(usage_small))
        .children(r.exhausted.then(|| {
            div()
                .h(px(12.0))
                .text_size(px(10.0))
                .line_height(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(crate::theme::current().error_row))
                .child(SharedString::from(get_text(lang, K::DetailWindowExhausted)))
        }))
}

/// Rows shown per display-detail section (Tauri MAX_ROWS_PER_SECTION).
const DETAIL_ROWS_PER_SECTION: usize = 24;

/// Fills each "{}" in order with the given values.
pub(super) fn fill(template: &str, values: &[String]) -> String {
    let mut out = template.to_string();
    for v in values {
        out = out.replacen("{}", v, 1);
    }
    out
}

/// Whole numbers without a decimal, others with one.
fn count_text(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

/// Groups consecutive details that share a section title (ProviderDisplayRow).
fn detail_groups(items: &[DisplayDetail]) -> Vec<(Option<String>, Vec<&DisplayDetail>)> {
    let mut groups: Vec<(Option<String>, Vec<&DisplayDetail>)> = Vec::new();
    for item in items {
        let title = item.section_title.clone().filter(|t| !t.trim().is_empty());
        let same = groups.last().is_some_and(|(last, _)| *last == title);
        if same {
            if let Some((_, list)) = groups.last_mut() {
                list.push(item);
            }
        } else {
            groups.push((title, vec![item]));
        }
    }
    groups
}

/// Thin progress bar for a display detail (0 to 100).
fn detail_bar(pct: f32) -> Div {
    div()
        .relative()
        .w_full()
        .h(px(6.0))
        .rounded(px(3.0))
        .bg(white(0.1))
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(relative(pct / 100.0))
                .rounded(px(3.0))
                .bg(rgb(crate::theme::current().accent)),
        )
}

/// One display detail: title and value on a line, then the bar when it has progress.
fn detail_row(item: &DisplayDetail, lang: codexbar::settings::Language, hide: bool) -> Div {
    let text = |value: &str| localize_provider_text(&redact_emails_in_text(value, hide), lang);
    let title = localize_window_label(
        &hide_emails_in_title(&item.title, hide),
        lang,
        None,
        None,
        None,
    );
    let value = match (&item.value, &item.secondary_value) {
        (Some(v), Some(s)) => format!("{} {}", text(v), text(s)),
        (Some(v), None) => text(v),
        (None, Some(s)) => text(s),
        (None, None) => String::new(),
    };
    let mut head = div()
        .h(px(USAGE_LINE_H))
        .flex()
        .justify_between()
        .gap(px(8.0))
        .child(usage_small(title));
    if !value.is_empty() {
        head = head.child(usage_small(value).text_color(rgb(crate::theme::current().text)));
    }
    let mut col = div().flex().flex_col().gap(px(4.0)).child(head);
    if let Some((used, total)) = item.progress
        && used.is_finite()
        && total.is_finite()
        && total > 0.0
    {
        let pct = ((used / total) * 100.0).clamp(0.0, 100.0) as f32;
        col = col.child(detail_bar(pct));
    }
    if let Some(points) = item.chart.as_deref()
        && !points.is_empty()
    {
        let max = points.iter().map(|point| point.value).max().unwrap_or(0);
        let max = if max == 0 { 1 } else { max } as f32;
        let accent = rgb(crate::theme::current().accent);
        let bars = points.iter().map(move |point| {
            let ratio = (point.value as f32 / max).clamp(0.0, 1.0);
            div()
                .flex_1()
                .h(relative(ratio))
                .rounded(px(1.0))
                .bg(accent)
        });
        col = col.child(
            div()
                .h(px(40.0))
                .w_full()
                .flex()
                .gap(px(1.0))
                .items_end()
                .children(bars),
        );
    }
    col
}

impl SettingsView {
    pub(crate) fn prov_usage(&self, id: ProviderId, _cx: &mut Context<Self>) -> Div {
        let cli = id.cli_name();
        let Some(entry) = self.providers.providers.iter().find(|p| p.id == cli) else {
            return div().hidden();
        };
        // Tauri renders nothing without a live snapshot.
        if !entry.error.as_deref().is_none_or(str::is_empty) {
            return div().hidden();
        }
        let mut display = Display::from_settings(&self.settings, &self.providers.providers);
        // Settings previews keep the single reset style (Countdown + Clock time is the menu only).
        display.reset_show_both = false;
        let hidden = self.settings.hidden_usage_item_ids(id);
        let now = chrono::Utc::now();
        let mut shown: Vec<(u8, Row)> = Vec::new();
        for (label, w, lane) in &entry.windows {
            if w.hidden {
                continue;
            }
            let key = usage_key(label, *lane, w.extra_id.as_deref());
            if usage_window_hidden(&hidden, &key) {
                continue;
            }
            let r = row(label, w, *lane, cli, &display, false, now);
            shown.push((usage_rank(&key), r));
        }
        let detail = provider_detail(cli);
        // Seeded display details already list the balance.
        if detail.as_ref().is_none_or(|d| d.display_details.is_empty()) {
            shown.extend(balance_row(entry, &display).map(|r| (0, r)));
        }
        if shown.is_empty()
            && detail
                .as_ref()
                .is_none_or(|d| d.inventory.is_empty() && d.display_details.is_empty())
        {
            return div().hidden();
        }
        shown.sort_by_key(|(rank, _)| *rank);
        let lang = self.lang();
        let mut rows: Vec<AnyElement> = shown
            .iter()
            .map(|(_, r)| usage_row(r, lang).into_any_element())
            .collect();
        let now_ts = now.timestamp() as f64;
        if let Some(note) =
            claude_plan_note(cli, detail.as_ref().and_then(|d| d.subscription.as_ref()))
        {
            let text = match note {
                PlanNote::Renews(date) => fill(&self.t(K::PlanRenewsOn), &[date]),
                PlanNote::Expires(date) => fill(&self.t(K::PlanExpiresOn), &[date]),
            };
            rows.push(usage_small(text).into_any_element());
        }
        for item in detail.iter().flat_map(|d| &d.inventory) {
            let count = fill(
                &self.t(K::InventoryAvailableCount),
                &[count_text(item.available_count)],
            );
            let mut col = div().flex().flex_col().gap(px(2.0)).child(
                usage_small(format!("{}: {}", item.title, count))
                    .text_color(rgb(crate::theme::current().text)),
            );
            if let Some(at) = item.next_expires_at {
                let text = match expiry(at, now_ts) {
                    Expiry::DueNow => self.t(K::NextExpiresDueNow).to_string(),
                    Expiry::Minutes(m) => fill(&self.t(K::NextExpiresInMinutes), &[m.to_string()]),
                    Expiry::HoursMinutes(h, m) => fill(
                        &self.t(K::NextExpiresInHoursMinutes),
                        &[h.to_string(), m.to_string()],
                    ),
                    Expiry::DaysHours(d, h) => fill(
                        &self.t(K::NextExpiresInDaysHours),
                        &[d.to_string(), h.to_string()],
                    ),
                };
                col = col.child(usage_small(text));
            }
            rows.push(col.into_any_element());
        }
        if let Some(d) = &detail {
            let hide = self.settings.hide_personal_info;
            let visible: Vec<DisplayDetail> = d
                .display_details
                .iter()
                .filter(|item| item.hides_at.is_none_or(|at| at > now))
                .cloned()
                .collect();
            for (title, items) in detail_groups(&visible) {
                let mut col = div().flex().flex_col().gap(px(6.0));
                if let Some(title) = title {
                    let title = localize_window_label(
                        &hide_emails_in_title(&title, hide),
                        lang,
                        None,
                        None,
                        None,
                    );
                    col = col.child(usage_title(title));
                }
                for item in items.into_iter().take(DETAIL_ROWS_PER_SECTION) {
                    col = col.child(detail_row(item, lang, hide));
                }
                rows.push(col.into_any_element());
            }
        }
        SettingsView::group(Some(self.t(K::ProviderUsage)), rows, None)
    }
}
