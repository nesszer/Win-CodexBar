//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageSection.tsx (174 lines).
//! Ported: the usage bars in order (session, weekly, model-specific, tertiary, extras) with their
//! percent, reset, meta and detail text, the pace tick, workday markers, Blocked and Info rows, the
//! Exhausted label, and the hidden-item filter. Hidden if the key or the window title is in the
//! provider's hidden list (the visibility section writes titles). Not ported: the usage inventory,
//! the Claude plan note and the detail groups; shown as one captioned row, never hidden.
use super::*;
use crate::model::{Display, Lane, Row, RowKind, row};
use gpui::{FontWeight, Hsla, relative, rgba};

const USAGE_LINE_H: f32 = 13.0;
const USAGE_DEFICIT: u32 = 0xff3b30;
const USAGE_RESERVE: u32 = 0x34c759;

fn usage_small(text: String) -> Div {
    div()
        .h(px(USAGE_LINE_H))
        .text_size(px(10.0))
        .line_height(px(USAGE_LINE_H))
        .text_color(rgb(TEXT_2))
        .child(text)
}

fn usage_title(text: String) -> Div {
    div()
        .h(px(16.0))
        .text_size(px(13.0))
        .line_height(px(16.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(TEXT))
        .child(text)
}

fn usage_not_ported() -> AnyElement {
    div()
        .text_size(px(11.0))
        .text_color(rgb(TEXT_2))
        .child("Not ported to GPUI yet.")
        .into_any_element()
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
    let fill = if r.exhausted { ERROR } else { ACCENT };
    let gap: Hsla = rgba((BG << 8) | 0xe6).into();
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
        bar = bar.child(strip(m.percent, tick_w, rgba((TEXT << 8) | tick_a).into()));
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
fn usage_row(r: &Row) -> Div {
    let col = div().flex().flex_col().gap(px(6.0));
    match &r.kind {
        RowKind::Blocked => {
            return col
                .child(usage_title(r.label.clone()))
                .child(usage_small("Blocked by monthly limit".into())); // TODO locale
        }
        RowKind::Info { primary, secondary } => {
            return col.child(usage_title(r.label.clone())).child(
                div()
                    .h(px(USAGE_LINE_H))
                    .flex()
                    .justify_between()
                    .gap(px(8.0))
                    .child(usage_small(primary.clone()).text_color(rgb(TEXT)))
                    .children(secondary.clone().map(usage_small)),
            );
        }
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
                    .map(|p| usage_small(p).text_color(rgb(TEXT))),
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
                .text_color(rgb(ERROR))
                .child("Exhausted") // TODO locale
        }))
}

impl SettingsView {
    pub(crate) fn prov_usage(&self, id: ProviderId, _cx: &mut Context<Self>) -> Div {
        let cli = id.cli_name();
        let Some(entry) = self.providers.providers.iter().find(|p| p.id == cli) else {
            return div();
        };
        // Tauri renders nothing without a live snapshot.
        if !entry.error.as_deref().is_none_or(str::is_empty) {
            return div();
        }
        let display = Display::from_settings(&self.settings, &self.providers.providers);
        let hidden = self.settings.hidden_usage_item_ids(id);
        let now = chrono::Utc::now();
        let mut shown: Vec<(u8, Row)> = Vec::new();
        for (label, w, lane) in &entry.windows {
            if w.hidden {
                continue;
            }
            let key = usage_key(label, *lane, w.extra_id.as_deref());
            if hidden.contains(&key) || hidden.contains(label) {
                continue;
            }
            let r = row(label, w, *lane, cli, &display, false, now);
            shown.push((usage_rank(&key), r));
        }
        if shown.is_empty() {
            return div();
        }
        shown.sort_by_key(|(rank, _)| *rank);
        let mut rows: Vec<AnyElement> = shown
            .iter()
            .map(|(_, r)| usage_row(r).into_any_element())
            .collect();
        rows.push(usage_not_ported());
        SettingsView::group(Some(self.t(K::ProviderUsage)), rows, None)
    }
}
