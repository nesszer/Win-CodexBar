//! Share Stats: the Share button in the Usage & Spend tab and its dialog.
//! Ported from apps/desktop-tauri/src/surfaces/settings/tabs/UsageSpendTab.tsx (Share, its error line)
//! and the formatting in apps/desktop-tauri/src/lib/usageSpendSharing.ts (columns, cells, footer, empty state).
//!
//! Share opens a dialog over the Settings window with a preview of the card: title, subtitle,
//! the six Tauri columns (Provider, the period, 7 days, 30 days, Currency, Source), rows from the visible
//! summary, the empty state "No spend data yet.", and the footer "Data through <day> · N subscriptions".
//! The day reads "Oct 1, 2026" only when the summary's dashboardTimezone is a valid IANA name, as in
//! Tauri; otherwise it shows the raw YYYY-MM-DD value.
//! "Copy text" puts the same card as tab-separated text on the clipboard. "Save PNG" crops the drawn
//! card out of the Settings window (Windows: PrintWindow) and writes a PNG (WIC). Notices and errors
//! show inside the dialog. Close and a click on the backdrop close it.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::super::MENU_BG;
use super::*;
use codexbar::cost_reporting_period::CostTimeZone;
use gpui::{Bounds, IntoElement, Pixels, Window, canvas};

/// Tauri column widths in px (usageSpendShareColumns colW). They sum to 680, the card's inner width.
const COL_W: [f32; 6] = [150.0, 130.0, 100.0, 100.0, 70.0, 130.0];
const CARD_PAD: f32 = 24.0;
const CARD_W: f32 = 730.0;
const ROW_H: f32 = 28.0;
const SUBTITLE: &str = "Win-CodexBar · local estimates · no account emails";
const NO_DATA: &str = "No spend data yet.";

/// State kept in `SpendState.share`.
#[derive(Default)]
pub(crate) struct ShareState {
    pub(crate) open: bool,
    pub(crate) card: Option<ShareCard>,
    /// Dialog notice: Ok is informational, Err is an error.
    pub(crate) notice: Option<Result<String, String>>,
    /// Card bounds in window pixels, recorded by `card_bounds_probe` on each paint (Save PNG crops them).
    pub(crate) card_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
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
pub(crate) fn metric_text(
    cost: Option<f64>,
    tokens: Option<f64>,
    lower_bound: bool,
    currency: &str,
) -> String {
    let floor = if lower_bound { "≥" } else { "" };
    let mut parts = Vec::new();
    if let Some(c) = cost.filter(|c| c.is_finite()) {
        parts.push(format!("{floor}{}", format_money(Some(c), currency)));
    }
    if let Some(t) = tokens.filter(|t| t.is_finite()) {
        parts.push(format!(
            "{floor}{} tokens",
            group_thousands(t.max(0.0).round() as u64)
        ));
    }
    if parts.is_empty() {
        "—".to_string()
    } else {
        parts.join(" · ")
    }
}

/// True when the row's flag under `key` is exactly `true`.
fn row_flag(row: &Value, key: &str) -> bool {
    row.get(key).and_then(|v| v.as_bool()) == Some(true)
}

/// One summary row as the six share cells. A blank currency reads as USD.
pub(crate) fn cells_for(row: &Value) -> [String; 6] {
    let raw = string(row, "currency");
    let currency = if raw.is_empty() { "USD" } else { raw };
    let complete_cost = num(row, "periodCost");
    let period_cost = if complete_cost.is_none()
        && let Some(subtotal) = super::estimate_subtotal(row, "periodEstimate")
    {
        super::format_spend_metric(
            None,
            num(row, "periodTokens"),
            currency,
            "tokens",
            Some(subtotal),
            "≥{}",
            row_flag(row, "periodTokensLowerBound"),
        )
    } else {
        metric_text(
            complete_cost,
            num(row, "periodTokens"),
            row_flag(row, "periodTokensLowerBound"),
            currency,
        )
    };
    [
        string(row, "displayName").to_string(),
        period_cost,
        super::format_spend_metric(
            num(row, "sevenDay"),
            num(row, "sevenDayTokens"),
            currency,
            "tokens",
            super::estimate_subtotal(row, "sevenDayEstimate"),
            "≥{} known",
            row_flag(row, "sevenDayTokensLowerBound"),
        ),
        super::format_spend_metric(
            num(row, "thirtyDay"),
            num(row, "thirtyDayTokens"),
            currency,
            "tokens",
            super::estimate_subtotal(row, "thirtyDayEstimate"),
            "≥{} known",
            row_flag(row, "thirtyDayTokensLowerBound"),
        ),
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

/// formatUsageSpendReportingDay: "2026-10-01" becomes "Oct 1, 2026" when `zone` is a valid IANA
/// timezone (Tauri checks it with Intl; an empty or unknown zone keeps the raw day). The zone never
/// moves the day. Anything else is shown as given.
pub(crate) fn reporting_day_label(day: &str, zone: &str) -> String {
    match chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") {
        Ok(date) if CostTimeZone::is_valid_identifier(zone) => {
            date.format("%b %-d, %Y").to_string()
        }
        _ => day.to_string(),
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
        reporting_day_label(day, string(summary, "dashboardTimezone")),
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
        self.spend.share.open = true;
        self.spend.share.card = Some(build_card(&summary, &title, &period_label));
        self.spend.share.notice = None;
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
            .relative()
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
            )
            .child(card_bounds_probe(self.spend.share.card_bounds.clone()));

        let notice = self.spend.share.notice.clone().map(|result| {
            let (msg, color) = match result {
                Ok(msg) => (msg, rgb(crate::theme::DARK.text_2)),
                Err(msg) => (msg, rgb(crate::theme::DARK.error_row)),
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
                Self::button("share-copy", "Copy text".into(), false).on_press(cx.listener(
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
                Self::button("share-png", "Save PNG".into(), false)
                    .on_press(cx.listener(|this, _, window, cx| this.save_share_png(window, cx))),
            )
            .child(
                Self::button("share-close", self.t(K::WindowClose), false).on_press(cx.listener(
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
                .role(Role::Button)
                .aria_label(self.t(K::ActionClose))
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::rgba(0x00000080))
                .flex()
                .items_center()
                .justify_center()
                .on_press(cx.listener(|this, _, _, cx| {
                    this.spend.share.open = false;
                    cx.notify();
                }))
                .child(dialog)
                .into_any_element(),
        )
    }
}

/// Raw BGRA pixels of the cropped card, alpha forced opaque.
pub(crate) struct CardImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bgra: Vec<u8>,
}

/// Paints nothing. It records where the card was laid out, so Save PNG can crop it.
fn card_bounds_probe(slot: Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| slot.set(Some(bounds)), |_, _, _, _| {})
        .absolute()
        .inset_0()
}

impl SettingsView {
    /// Save PNG: crops the card from the last paint, then asks where to save it.
    fn save_share_png(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bounds) = self.spend.share.card_bounds.get() else {
            let msg = get_text(self.lang(), K::ShareOpenDialogFirst);
            self.spend.share.notice = Some(Err(msg));
            cx.notify();
            return;
        };
        let image = match capture_card(window, bounds, self.lang()) {
            Ok(image) => image,
            Err(err) => {
                self.spend.share.notice = Some(Err(err));
                cx.notify();
                return;
            }
        };
        let dir = std::env::var_os("USERPROFILE")
            .map(|home| PathBuf::from(home).join("Documents"))
            .unwrap_or_else(|| PathBuf::from("."));
        let rx = cx.prompt_for_new_path(&dir, Some("codexbar-usage-spend.png"));
        let lang = self.lang();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let saved = path.display().to_string();
            let result = encode_png(&image, &path, lang)
                .map(|_| format_locale(lang, K::ShareSavedTo, &[&saved]));
            this.update(cx, |this, cx| {
                this.spend.share.notice = Some(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(windows)]
const PW_CLIENTONLY_RENDERFULL: u32 = 3; // PW_CLIENTONLY | PW_RENDERFULLCONTENT

/// Copies the card's rectangle out of a top-down 32-bit client bitmap.
#[cfg(windows)]
fn crop_bgra(src: *const u8, win_w: i32, x0: i32, y0: i32, cw: i32, ch: i32) -> CardImage {
    let mut bgra = Vec::with_capacity((cw * ch * 4) as usize);
    for row in 0..ch {
        let start = (((y0 + row) * win_w + x0) * 4) as usize;
        // SAFETY: the bitmap is win_w * win_h pixels and the crop lies inside it (clamped in capture_card).
        let line = unsafe { std::slice::from_raw_parts(src.add(start), (cw * 4) as usize) };
        bgra.extend_from_slice(line);
    }
    for px in bgra.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    CardImage {
        width: cw as u32,
        height: ch as u32,
        bgra,
    }
}

/// Renders the Settings window with PrintWindow into a DIB and crops the card's rectangle.
#[cfg(windows)]
fn capture_card(
    window: &Window,
    card: Bounds<Pixels>,
    lang: codexbar::settings::Language,
) -> Result<CardImage, String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, HGDIOBJ, SelectObject,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return Err(format_locale(lang, K::ShareErrNoWindowHandle, &[]));
    };
    let RawWindowHandle::Win32(raw) = handle.as_raw() else {
        return Err(format_locale(lang, K::ShareErrNeedsWin32, &[]));
    };
    let hwnd = HWND(raw.hwnd.get() as *mut core::ffi::c_void);

    let mut client = RECT::default();
    unsafe { GetClientRect(hwnd, &mut client) }
        .map_err(|e| format_locale(lang, K::ShareErrClientRect, &[&e.to_string()]))?;
    let win_w = (client.right - client.left).max(1);
    let win_h = (client.bottom - client.top).max(1);

    // Logical card bounds to physical client pixels, clamped to the window.
    let scale = window.scale_factor();
    let (left, top) = (f32::from(card.origin.x), f32::from(card.origin.y));
    let (right, bottom) = (
        left + f32::from(card.size.width),
        top + f32::from(card.size.height),
    );
    let x0 = ((left * scale).floor() as i32).clamp(0, win_w - 1);
    let y0 = ((top * scale).floor() as i32).clamp(0, win_h - 1);
    let x1 = ((right * scale).ceil() as i32).clamp(x0 + 1, win_w);
    let y1 = ((bottom * scale).ceil() as i32).clamp(y0 + 1, win_h);
    let (cw, ch) = (x1 - x0, y1 - y0);

    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: win_w,
            biHeight: -win_h, // negative: top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut image = None;
    unsafe {
        let mem = CreateCompatibleDC(None);
        if !mem.0.is_null() {
            if let Ok(dib) = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                if !bits.is_null() {
                    let old = SelectObject(mem, HGDIOBJ(dib.0));
                    if PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(PW_CLIENTONLY_RENDERFULL))
                        .as_bool()
                    {
                        image = Some(crop_bgra(bits as *const u8, win_w, x0, y0, cw, ch));
                    }
                    SelectObject(mem, old);
                }
                let _ = DeleteObject(HGDIOBJ(dib.0));
            }
            let _ = DeleteDC(mem);
        }
    }
    image.ok_or_else(|| format_locale(lang, K::ShareErrCaptureFailed, &[]))
}

/// Writes the captured card as a PNG through WIC.
#[cfg(windows)]
fn encode_png(
    image: &CardImage,
    path: &Path,
    lang: codexbar::settings::Language,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let started = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let result = write_png(image, &wide, lang);
    if started {
        unsafe { CoUninitialize() };
    }
    result
}

#[cfg(windows)]
fn write_png(
    image: &CardImage,
    wide_path: &[u16],
    lang: codexbar::settings::Language,
) -> Result<(), String> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
        IWICImagingFactory, WICBitmapEncoderNoCache,
    };
    use windows::Win32::System::Com::StructuredStorage::IPropertyBag2;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IStream};
    use windows::core::{IUnknown, Interface, PCWSTR};

    const GENERIC_WRITE: u32 = 0x4000_0000;
    fn wic<T>(r: windows::core::Result<T>, what: &str) -> Result<T, String> {
        r.map_err(|e| format!("{what}: {e}"))
    }
    unsafe {
        let factory: IWICImagingFactory = wic(
            CoCreateInstance(
                &CLSID_WICImagingFactory,
                None::<&IUnknown>,
                CLSCTX_INPROC_SERVER,
            ),
            "WIC factory",
        )?;
        let stream = wic(factory.CreateStream(), "WIC stream")?;
        wic(
            stream.InitializeFromFilename(PCWSTR(wide_path.as_ptr()), GENERIC_WRITE),
            "WIC open file",
        )?;
        let istream: IStream = wic(stream.cast(), "WIC stream cast")?;
        let encoder = wic(
            factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()),
            "WIC encoder",
        )?;
        wic(
            encoder.Initialize(&istream, WICBitmapEncoderNoCache),
            "WIC encoder init",
        )?;
        let mut frame = None;
        let mut props = None;
        wic(encoder.CreateNewFrame(&mut frame, &mut props), "WIC frame")?;
        let Some(frame) = frame else {
            return Err(format_locale(lang, K::ShareErrWicNoFrame, &[]));
        };
        wic(frame.Initialize(None::<&IPropertyBag2>), "WIC frame init")?;
        wic(frame.SetSize(image.width, image.height), "WIC size")?;
        let mut format = GUID_WICPixelFormat32bppBGRA;
        wic(frame.SetPixelFormat(&mut format), "WIC pixel format")?;
        wic(
            frame.WritePixels(image.height, image.width * 4, &image.bgra),
            "WIC pixels",
        )?;
        wic(frame.Commit(), "WIC frame commit")?;
        wic(encoder.Commit(), "WIC commit")?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn capture_card(
    _window: &Window,
    _card: Bounds<Pixels>,
    lang: codexbar::settings::Language,
) -> Result<CardImage, String> {
    Err(format_locale(lang, K::ShareErrNotWindows, &[]))
}

#[cfg(not(windows))]
fn encode_png(
    _image: &CardImage,
    _path: &Path,
    lang: codexbar::settings::Language,
) -> Result<(), String> {
    Err(format_locale(lang, K::ShareErrNotWindows, &[]))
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
            metric_text(Some(55.2), Some(12_360_000.0), false, "USD"),
            "$55.20 · 12,360,000 tokens"
        );
    }

    #[test]
    fn metric_cost_only_and_unknown() {
        assert_eq!(metric_text(Some(1.5), None, false, "USD"), "$1.50");
        assert_eq!(metric_text(None, None, false, "USD"), "—");
        assert_eq!(metric_text(Some(f64::NAN), None, false, "USD"), "—");
    }

    #[test]
    fn metric_clamps_negative_tokens() {
        assert_eq!(metric_text(None, Some(-5.0), false, "USD"), "0 tokens");
        assert_eq!(
            metric_text(None, Some(1_200_000.0), true, "USD"),
            "≥1,200,000 tokens"
        );
    }

    #[test]
    fn metric_lower_bound_prefixes_cost_and_tokens() {
        assert_eq!(
            metric_text(Some(1.5), Some(900.0), true, "USD"),
            "≥$1.50 · ≥900 tokens"
        );
        assert_eq!(
            metric_text(Some(1.5), Some(900.0), false, "USD"),
            "$1.50 · 900 tokens"
        );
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
        assert_eq!(
            reporting_day_label("2026-10-01", "America/Los_Angeles"),
            "Oct 1, 2026"
        );
        assert_eq!(
            reporting_day_label("not-a-day", "America/Los_Angeles"),
            "not-a-day"
        );
    }

    #[test]
    fn timezone_keeps_the_day_or_falls_back() {
        assert_eq!(
            reporting_day_label("2026-10-01", "Pacific/Kiritimati"),
            "Oct 1, 2026"
        );
        assert_eq!(
            reporting_day_label("2026-10-01", "Pacific/Norfolk"),
            "Oct 1, 2026"
        );
        assert_eq!(reporting_day_label("2026-10-01", "Not/AZone"), "2026-10-01");
        assert_eq!(reporting_day_label("2026-10-01", ""), "2026-10-01");
        assert_eq!(
            reporting_day_label("2026-02-31", "America/Los_Angeles"),
            "2026-02-31"
        );
    }

    #[test]
    fn footer_falls_back_to_raw_day_without_valid_zone() {
        let bad = json!({"reportingDay": "2026-12-18", "dashboardTimezone": "Not/AZone", "rows": [codex_row()]});
        assert_eq!(
            footer_text(&bad),
            "Data through 2026-12-18 · 1 subscription"
        );
    }

    #[test]
    fn footer_counts_subscriptions() {
        let one = json!({"reportingDay": "2026-12-18", "dashboardTimezone": "America/Los_Angeles", "rows": [codex_row()]});
        assert_eq!(
            footer_text(&one),
            "Data through Dec 18, 2026 · 1 subscription"
        );
        let two = json!({"reportingDay": "2026-12-18", "dashboardTimezone": "America/Los_Angeles", "rows": [codex_row(), codex_row()]});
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
