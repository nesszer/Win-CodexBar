//! Share Stats: the Share button in the Usage & Spend tab and its dialog.
//! Ported from apps/desktop-tauri/src/surfaces/settings/tabs/UsageSpendTab.tsx (Share, its error line)
//! and the formatting in apps/desktop-tauri/src/lib/usageSpendSharing.ts (columns, cells, footer, empty state).
//!
//! Ported: Share opens a dialog over the Settings window with a preview of the card: title, subtitle,
//! the six Tauri columns (Provider, the period, 7 days, 30 days, Currency, Source), rows from the visible
//! summary, the empty state "No spend data yet.", and the footer "Data through <day> · N subscriptions".
//! "Copy text" puts the same card as tab-separated text on the clipboard. Notices and errors show inside
//! the dialog. Close and a click on the backdrop close it.
//!
//! Not ported: "Save PNG". The Tauri build draws the card to a canvas and downloads a PNG. The GPUI
//! spike has no PNG encoder crate in apps/desktop-gpui/Cargo.toml, so the button shows a notice instead.
//! Also not ported: Tauri's check of the summary's IANA timezone (the day is shown from its YYYY-MM-DD value).

use super::super::MENU_BG;
use super::*;

/// Tauri column widths in px (usageSpendShareColumns colW). They sum to 680, the card's inner width.
const COL_W: [f32; 6] = [150.0, 130.0, 100.0, 100.0, 70.0, 130.0];
const CARD_PAD: f32 = 24.0;
const CARD_W: f32 = 730.0;
const ROW_H: f32 = 28.0;
const SUBTITLE: &str = "Win-CodexBar · local estimates · no account emails";
const NO_DATA: &str = "No spend data yet.";
const PNG_NOT_PORTED: &str = "Save PNG is not ported to GPUI yet: it needs a PNG encoder crate that apps/desktop-gpui/Cargo.toml does not list.";

/// State kept in `SpendState.share`.
#[derive(Default)]
pub(crate) struct ShareState {
    pub(crate) open: bool,
    pub(crate) card: Option<ShareCard>,
    /// Dialog notice: Ok is informational, Err is an error.
    pub(crate) notice: Option<Result<String, String>>,
}

/// The card as shown in the dialog and copied as text. Built once when Share is clicked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShareCard {
    pub(crate) title: String,
    pub(crate) headers: [String; 6],
    pub(crate) rows: Vec<[String; 6]>,
    pub(crate) footer: String,
}

/// formatSpendMetric with no known-subtotal template: "$cost · N tokens". A missing or non-finite part is left out.
pub(crate) fn metric_text(cost: Option<f64>, tokens: Option<f64>, currency: &str) -> String {
    let mut parts = Vec::new();
    if let Some(c) = cost.filter(|c| c.is_finite()) {
        parts.push(format_money(Some(c), currency));
    }
    if let Some(t) = tokens.filter(|t| t.is_finite()) {
        parts.push(format!(
            "{} tokens",
            group_thousands(t.max(0.0).round() as u64)
        ));
    }
    if parts.is_empty() {
        "—".to_string()
    } else {
        parts.join(" · ")
    }
}

/// One summary row as the six share cells. A blank currency reads as USD.
pub(crate) fn cells_for(row: &Value) -> [String; 6] {
    let raw = string(row, "currency");
    let currency = if raw.is_empty() { "USD" } else { raw };
    [
        string(row, "displayName").to_string(),
        metric_text(num(row, "periodCost"), num(row, "periodTokens"), currency),
        metric_text(num(row, "sevenDay"), num(row, "sevenDayTokens"), currency),
        metric_text(num(row, "thirtyDay"), num(row, "thirtyDayTokens"), currency),
        currency.to_string(),
        string(row, "source").to_string(),
    ]
}

/// Header cells; the second is the reporting period's label.
pub(crate) fn columns(period: &str) -> [String; 6] {
    [
        "Provider", period, "7 days", "30 days", "Currency", "Source",
    ]
    .map(|s| s.to_string())
}

/// formatUsageSpendReportingDay: "2026-10-01" becomes "Oct 1, 2026". Anything else is shown as given.
pub(crate) fn reporting_day_label(day: &str) -> String {
    match chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") {
        Ok(date) => date.format("%b %-d, %Y").to_string(),
        Err(_) => day.to_string(),
    }
}

/// usageSpendSubscriptionCaption.
pub(crate) fn subscription_caption(n: usize) -> String {
    if n == 1 {
        "1 subscription".to_string()
    } else {
        format!("{n} subscriptions")
    }
}

/// usageSpendShareFooter. Empty when the summary has no reportingDay.
pub(crate) fn footer_text(summary: &Value) -> String {
    let day = string(summary, "reportingDay");
    if day.is_empty() {
        return String::new();
    }
    format!(
        "Data through {} · {}",
        reporting_day_label(day),
        subscription_caption(array(summary, "rows").len())
    )
}

pub(crate) fn build_card(summary: &Value, title: &str, period: &str) -> ShareCard {
    ShareCard {
        title: title.to_string(),
        headers: columns(period),
        rows: array(summary, "rows").iter().map(cells_for).collect(),
        footer: footer_text(summary),
    }
}

/// The card as plain text for the clipboard: title, subtitle, header, rows (or the empty line), footer.
pub(crate) fn card_text(card: &ShareCard) -> String {
    let mut lines = vec![
        card.title.clone(),
        SUBTITLE.to_string(),
        card.headers.join("\t"),
    ];
    if card.rows.is_empty() {
        lines.push(NO_DATA.to_string());
    }
    lines.extend(card.rows.iter().map(|row| row.join("\t")));
    if !card.footer.is_empty() {
        lines.push(card.footer.clone());
    }
    lines.join("\n")
}

/// One table row with the Tauri column widths. Long text ends in an ellipsis.
fn share_row(cells: &[String; 6], header: bool) -> Div {
    let size = if header { 12.0 } else { 13.0 };
    let mut row = div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(ROW_H))
        .text_size(px(size));
    if header {
        row = row.font_weight(FontWeight::SEMIBOLD);
    }
    for (i, cell) in cells.iter().enumerate() {
        let color: Hsla = if header {
            rgb(0x9fb0c8).into()
        } else if i == 0 {
            rgb(0xe7ecf3).into()
        } else {
            rgb(0xc5d0e0).into()
        };
        row = row.child(
            div()
                .w(px(COL_W[i]))
                .flex_none()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_color(color)
                .child(SharedString::from(cell.clone())),
        );
    }
    row
}

impl SettingsView {
    /// The Share Stats button. Uses the visible summary, as the Tauri onShare does.
    pub(crate) fn share_stats(&mut self, cx: &mut Context<Self>) {
        let Some(summary) = self.visible() else {
            self.spend.notice = Some(Err(self.t(K::UsageSpendShareEmpty).to_string()));
            cx.notify();
            return;
        };
        let period = CostReportingPeriod::parse(string(&summary, "reportingPeriod"))
            .unwrap_or(self.settings.spend_dashboard_period);
        let period_label = self.period_label(period, false).to_string();
        let title = self.t(K::UsageSpendTitle).to_string();
        self.spend.share = ShareState {
            open: true,
            card: Some(build_card(&summary, &title, &period_label)),
            notice: None,
        };
        cx.notify();
    }

    /// The share dialog, drawn over the whole Settings window while it is open.
    pub(crate) fn share_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.spend.share.open {
            return None;
        }
        let card = self.spend.share.card.as_ref()?;

        let body = if card.rows.is_empty() {
            div()
                .flex_none()
                .h(px(ROW_H))
                .flex()
                .items_center()
                .text_size(px(13.0))
                .text_color(rgb(0xc5d0e0))
                .child(NO_DATA)
                .into_any_element()
        } else {
            div()
                .id("share-rows")
                .flex()
                .flex_col()
                .max_h(px(300.0))
                .overflow_y_scroll()
                .children(card.rows.iter().map(|row| share_row(row, false)))
                .into_any_element()
        };

        let card_el = div()
            .id("share-card")
            .w(px(CARD_W))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(CARD_PAD))
            .bg(rgb(0x0f1419))
            .border_1()
            .border_color(rgb(0x243044))
            .rounded(px(10.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(0xe7ecf3))
                    .child(SharedString::from(card.title.clone())),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(0x8b9bb4))
                    .child(SUBTITLE),
            )
            .child(div().mt(px(8.0)).child(share_row(&card.headers, true)))
            .child(body)
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(0x8b9bb4))
                    .child(SharedString::from(card.footer.clone())),
            );

        let notice = self.spend.share.notice.clone().map(|result| {
            let (msg, color) = match result {
                Ok(msg) => (msg, rgb(TEXT_2)),
                Err(msg) => (msg, rgb(ERROR)),
            };
            div()
                .text_size(px(12.0))
                .text_color(color)
                .child(SharedString::from(msg))
        });

        let buttons = div()
            .flex()
            .gap(px(8.0))
            .child(
                Self::button("share-copy", "Copy text".into(), false).on_click(cx.listener(
                    |this, _, _, cx| {
                        let text = this.spend.share.card.as_ref().map(card_text);
                        if let Some(text) = text {
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            this.spend.share.notice = Some(Ok(this.t(K::PanelCopied).to_string()));
                        }
                        cx.notify();
                    },
                )),
            )
            .child(
                Self::button("share-png", "Save PNG".into(), false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.spend.share.notice = Some(Err(PNG_NOT_PORTED.to_string()));
                        cx.notify();
                    },
                )),
            )
            .child(
                Self::button("share-close", self.t(K::WindowClose), false).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.spend.share.open = false;
                        cx.notify();
                    },
                )),
            );

        let dialog = div()
            .id("share-dialog")
            .w(px(CARD_W + 32.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .p(px(16.0))
            .bg(rgb(MENU_BG))
            .border_1()
            .border_color(white(0.12))
            .rounded(px(10.0))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(card_el)
            .children(notice)
            .child(buttons);

        Some(
            div()
                .id("share-sheet")
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::rgba(0x00000080))
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.spend.share.open = false;
                    cx.notify();
                }))
                .child(dialog)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn codex_row() -> Value {
        json!({
            "displayName": "Codex", "periodCost": 55.2, "periodTokens": 12360000,
            "sevenDay": 12.88, "sevenDayTokens": 2884000,
            "thirtyDay": 55.2, "thirtyDayTokens": 12360000,
            "currency": "USD", "source": "local"
        })
    }

    #[test]
    fn metric_joins_cost_and_tokens() {
        assert_eq!(
            metric_text(Some(55.2), Some(12_360_000.0), "USD"),
            "$55.20 · 12,360,000 tokens"
        );
    }

    #[test]
    fn metric_cost_only_and_unknown() {
        assert_eq!(metric_text(Some(1.5), None, "USD"), "$1.50");
        assert_eq!(metric_text(None, None, "USD"), "—");
        assert_eq!(metric_text(Some(f64::NAN), None, "USD"), "—");
    }

    #[test]
    fn metric_clamps_negative_tokens() {
        assert_eq!(metric_text(None, Some(-5.0), "USD"), "0 tokens");
    }

    #[test]
    fn cells_follow_tauri_columns() {
        let expected = [
            "Codex",
            "$55.20 · 12,360,000 tokens",
            "$12.88 · 2,884,000 tokens",
            "$55.20 · 12,360,000 tokens",
            "USD",
            "local",
        ];
        assert_eq!(cells_for(&codex_row()), expected.map(|s| s.to_string()));
    }

    #[test]
    fn blank_currency_reads_usd() {
        let mut row = codex_row();
        row["currency"] = json!("");
        let cells = cells_for(&row);
        assert_eq!(cells[4], "USD");
        assert!(cells[1].starts_with("$55.20"));
    }

    #[test]
    fn reporting_day_is_long_form_or_raw() {
        assert_eq!(reporting_day_label("2026-10-01"), "Oct 1, 2026");
        assert_eq!(reporting_day_label("not-a-day"), "not-a-day");
    }

    #[test]
    fn footer_counts_subscriptions() {
        let one = json!({"reportingDay": "2026-12-18", "rows": [codex_row()]});
        assert_eq!(
            footer_text(&one),
            "Data through Dec 18, 2026 · 1 subscription"
        );
        let two = json!({"reportingDay": "2026-12-18", "rows": [codex_row(), codex_row()]});
        assert_eq!(
            footer_text(&two),
            "Data through Dec 18, 2026 · 2 subscriptions"
        );
        let none = json!({"rows": []});
        assert_eq!(footer_text(&none), "");
        assert_eq!(subscription_caption(0), "0 subscriptions");
    }

    #[test]
    fn columns_use_period_header() {
        assert_eq!(columns("Period")[1], "Period");
        assert_eq!(columns("Period")[0], "Provider");
    }

    #[test]
    fn copy_text_has_header_and_empty_line() {
        let card = build_card(&json!({"rows": []}), "Usage", "Period");
        let text = card_text(&card);
        assert!(text.contains("Provider\tPeriod\t7 days\t30 days\tCurrency\tSource"));
        assert!(text.contains(NO_DATA));
    }

    #[test]
    fn copy_text_keeps_identity_out() {
        let mut row = codex_row();
        row["email"] = json!("user@example.com");
        let card = build_card(&json!({"rows": [row]}), "Usage", "Period");
        let text = card_text(&card);
        assert!(text.contains("Codex"));
        assert!(!text.contains('@'));
    }
}
