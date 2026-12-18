//! Tauri: hooks/useDeepSeekPricingStatus.ts and the DeepSeekPricing block of UsageDetailsSection.tsx.
//! Ported: the DeepSeek pricing block (period, current local time, next transition or a dash, effective date and
//! advice), computed from the codexbar pricing schedule on each render. Shown only when DeepSeek is enabled, as in
//! Tauri. The authType row is not here: identity.rs already renders it.
//! The pane repaints every 60 s while it shows DeepSeek, as Tauri's poll does, so the period, the current time and
//! the next transition stay current. The pricing transition toast is in notify.rs, polled app-wide as in Tauri.

use super::*;
use chrono::{DateTime, Local, TimeZone, Utc};
use codexbar::providers::deepseek::pricing::{EFFECTIVE_AT, PricingPeriod, status_at};
use gpui::EntityId;
use std::cell::RefCell;
use std::collections::HashSet;
use std::fmt::Display;
use std::time::Duration;

/// The period label key for a schedule period (Tauri's period switch).
fn period_label_key(period: PricingPeriod) -> K {
    match period {
        PricingPeriod::Standard => K::DeepSeekPricingStandard,
        PricingPeriod::Peak => K::DeepSeekPricingPeak,
        PricingPeriod::OffPeak => K::DeepSeekPricingOffPeak,
    }
}

/// A time as the Tauri command formats it, for example "2026-08-16 16:00:00 UTC".
fn format_time<Tz>(t: DateTime<Utc>, tz: &Tz) -> String
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    t.with_timezone(tz)
        .format("%Y-%m-%d %H:%M:%S %Z")
        .to_string()
}

/// A value row: the text on the right side of the field.
fn pricing_value(pal: crate::theme::Palette, text: String) -> AnyElement {
    div()
        .text_size(px(12.0))
        .text_color(rgb(pal.text))
        .child(text)
        .into_any_element()
}

const REPAINT_EVERY: Duration = Duration::from_secs(60);

thread_local! {
    // Main-thread state: settings views whose DeepSeek repaint loop is running.
    static PRICING_REPAINT: RefCell<HashSet<EntityId>> = RefCell::new(HashSet::new());
}

/// Repaints this view every 60 s while it lives, so the pricing rows re-evaluate the clock.
/// One loop per view; the loop ends when the view is dropped.
fn start_pricing_repaint(cx: &mut Context<SettingsView>) {
    let id = cx.entity_id();
    if !PRICING_REPAINT.with(|s| s.borrow_mut().insert(id)) {
        return;
    }
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(REPAINT_EVERY).await;
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                PRICING_REPAINT.with(|s| s.borrow_mut().remove(&id));
                break;
            }
        }
    })
    .detach();
}

impl SettingsView {
    pub(crate) fn prov_deepseek(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        if id.cli_name() != "deepseek" || !self.settings.enabled_providers.contains("deepseek") {
            return div().hidden();
        }
        start_pricing_repaint(cx);
        let pal = self.pal;
        let now = Utc::now();
        let schedule = status_at(now);
        let next = match schedule.next_transition {
            Some(t) => format_time(t, &Local),
            None => "\u{2014}".to_string(), // the dash Tauri shows when there is no next transition
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        rows.push(SettingsView::field_in(
            pal,
            self.t(K::DeepSeekPricingTitle),
            None,
            pricing_value(pal, self.t(period_label_key(schedule.period)).to_string()),
        ));
        rows.push(SettingsView::field_in(
            pal,
            self.t(K::DeepSeekPricingCurrent),
            None,
            pricing_value(pal, format_time(now, &Local)),
        ));
        rows.push(SettingsView::field_in(
            pal,
            self.t(K::DeepSeekPricingNext),
            None,
            pricing_value(pal, next),
        ));
        rows.push(SettingsView::field_in(
            pal,
            self.t(K::DeepSeekPricingEffective),
            None,
            pricing_value(pal, format_time(EFFECTIVE_AT, &Local)),
        ));
        let advice = div()
            .text_size(px(11.0))
            .text_color(rgb(pal.text_2))
            .child(self.t(K::DeepSeekPricingAdvice))
            .into_any_element();

        SettingsView::group_in(pal, None, rows, Some(advice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_period_maps_to_its_label_key() {
        assert!(matches!(
            period_label_key(PricingPeriod::Standard),
            K::DeepSeekPricingStandard
        ));
        assert!(matches!(
            period_label_key(PricingPeriod::Peak),
            K::DeepSeekPricingPeak
        ));
        assert!(matches!(
            period_label_key(PricingPeriod::OffPeak),
            K::DeepSeekPricingOffPeak
        ));
    }

    #[test]
    fn times_format_like_the_tauri_command() {
        let t = Utc.with_ymd_and_hms(2026, 8, 16, 16, 0, 0).unwrap();
        assert_eq!(format_time(t, &Utc), "2026-08-16 16:00:00 UTC");
    }
}
