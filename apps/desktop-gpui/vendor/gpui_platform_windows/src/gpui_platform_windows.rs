#![cfg(target_os = "windows")]

mod clipboard;
mod destination_list;
mod dialog;
mod direct_manipulation;
mod direct_write;
mod dispatcher;
mod display;
mod events;
mod graphics;
mod keyboard;
mod platform;
mod system_notifications;
mod system_settings;
mod util;
mod vsync;
mod window;
mod wrapper;

pub(crate) use clipboard::*;
pub(crate) use destination_list::*;
pub(crate) use direct_write::*;
pub(crate) use dispatcher::*;
pub(crate) use display::*;
pub(crate) use events::*;
pub(crate) use keyboard::*;
pub(crate) use platform::*;
pub(crate) use system_notifications::*;
pub(crate) use system_settings::*;
pub(crate) use util::*;
pub(crate) use vsync::*;
pub(crate) use window::*;
pub(crate) use wrapper::*;

pub use platform::WindowsPlatform;

/// CodexBar patch: sets the content scale for the window with this HWND.
/// Call it outside a GPUI update (GPUI drops callbacks while the app is borrowed).
pub fn set_content_scale(hwnd: isize, scale: f32) {
    window::apply_content_scale(hwnd, scale);
}

/// CodexBar patch: the content scale currently applied to the window with this HWND,
/// or 1.0 when the window is unknown.
pub fn content_scale(hwnd: isize) -> f32 {
    window::content_scale_for_hwnd(hwnd)
}

pub(crate) use windows::Win32::Foundation::HWND;
