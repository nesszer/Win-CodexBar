//! `--snap <view> <out.png>`: renders the real flyout `Panel` or `SettingsView`
//! offscreen through gpui's visual test context and writes it as a PNG. The data
//! comes from `CODEXBAR_SEED_USAGE_JSON`, the same loaders the app uses. Build with
//! `--features snap`; gpui's Metal shaders need Xcode's toolchain via `DEVELOPER_DIR`.

use std::{path::Path, sync::Arc, time::Instant};

use gpui::{AnyWindowHandle, AppContext, px, size};
use gpui_platform::current_platform;

use crate::{
    Assets, FlyoutMode, PANEL_W, build_panel, flyout_parts_from_store, install_store,
    load_providers, load_seed_accounts, load_spend,
    settings_window::{Pane, SettingsView, WIN_H, WIN_W, paint_trace},
};

/// Settings tabs accepted after `settings:`, matching `surface_target.rs`.
const TABS: [&str; 9] = [
    "general",
    "providers",
    "notifications",
    "menuBar",
    "menu",
    "usageSpend",
    "advanced",
    "hooks",
    "about",
];

pub fn run(view: &str, out: &Path) -> Result<(), String> {
    let mut cx =
        gpui::VisualTestAppContext::with_asset_source(current_platform(false), Arc::new(Assets));
    let (providers, spend, accounts) = (load_providers(), load_spend(), load_seed_accounts());
    cx.update(|app| install_store(providers, spend, accounts, app));
    let mut lap = Instant::now();
    let handle: AnyWindowHandle = if view == "flyout" {
        let height = cx.update(|app| flyout_parts_from_store(app).content_height);
        cx.open_offscreen_window(size(px(PANEL_W), px(height)), |window, cx| {
            let parts = flyout_parts_from_store(cx);
            cx.new(|cx| build_panel(parts, false, FlyoutMode::Snapshot, window, cx))
        })
        .map_err(|e| format!("open flyout: {e}"))?
        .into()
    } else {
        let tab = view
            .strip_prefix("settings:")
            .filter(|t| TABS.contains(t))
            .ok_or_else(|| format!("unknown view `{view}`; use flyout or settings:<tab>"))?;
        let window = cx
            .open_offscreen_window(size(px(WIN_W), px(WIN_H)), |window, cx| {
                cx.new(|cx| SettingsView::new(Pane::from_id(tab), window, cx))
            })
            .map_err(|e| format!("open settings: {e}"))?;
        paint_trace("snap open_offscreen_window", &mut lap);
        window.into()
    };
    cx.run_until_parked();
    paint_trace("snap run_until_parked", &mut lap);
    let image = cx
        .capture_screenshot(handle)
        .map_err(|e| format!("capture: {e}"))?;
    paint_trace("snap capture_screenshot", &mut lap);
    write_png(out, image.width(), image.height(), image.as_raw())
}

fn write_png(out: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for row in rgba.chunks(width as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib_stored(&raw));
    push_chunk(&mut png, b"IEND", &[]);
    std::fs::write(out, png).map_err(|e| format!("write {}: {e}", out.display()))
}

fn push_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

/// zlib stream made of stored (uncompressed) deflate blocks.
fn zlib_stored(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut blocks = data.chunks(65535).peekable();
    if blocks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(block) = blocks.next() {
        let last = blocks.peek().is_none();
        out.push(u8::from(last));
        let len = block.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in data {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
