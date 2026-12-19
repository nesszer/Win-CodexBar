//! `--snap <out.png>`: renders a view offscreen through gpui's visual test
//! context and writes it as a PNG. Build with `--features snap`.

use std::{path::Path, sync::Arc};

use gpui::{
    AnyWindowHandle, AppContext, Context, IntoElement, ParentElement, Render, Styled, Window, div, px,
    rgb, size,
};
use gpui_platform::current_platform;

use crate::Assets;

struct Probe;

impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x1e1e22))
            .text_color(rgb(0xf0f0f0))
            .p(px(16.0))
            .child("CodexBar snap probe")
    }
}

pub fn run(out: &Path) -> Result<(), String> {
    let mut cx = gpui::VisualTestAppContext::with_asset_source(
        current_platform(false),
        Arc::new(Assets),
    );
    let window = cx
        .open_offscreen_window(size(px(320.0), px(200.0)), |_, cx| cx.new(|_| Probe))
        .map_err(|e| format!("open window: {e}"))?;
    let handle: AnyWindowHandle = window.into();
    let image = cx
        .capture_screenshot(handle)
        .map_err(|e| format!("capture: {e}"))?;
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
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}
