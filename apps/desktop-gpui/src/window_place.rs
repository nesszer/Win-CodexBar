//! Puts a title-bar-less window exactly where it was asked to open.
//!
//! gpui_platform_windows 0.3.0 opens such a window half its border height
//! too high (calculate_window_rect takes a top border the window does not
//! have), while the origin it reports on a move is the real client top.
//! A saved position therefore came back 4 px higher on each restore.

use gpui::{App, Pixels, Point, Window};

/// After the window is placed, moves it so its client area starts at `want`.
pub fn pin_origin(window: &Window, want: Point<Pixels>, cx: &mut App) {
    window.defer(cx, move |window, _| pin_now(window, want));
}

#[cfg(windows)]
fn pin_now(window: &Window, want: Point<Pixels>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(h.hwnd.get() as *mut core::ffi::c_void);
    let s = window.scale_factor();
    let want_x = (f32::from(want.x) * s).round() as i32;
    let want_y = (f32::from(want.y) * s).round() as i32;
    unsafe {
        let mut client = POINT::default();
        if !ClientToScreen(hwnd, &mut client).as_bool() {
            return;
        }
        let (dx, dy) = (want_x - client.x, want_y - client.y);
        if dx == 0 && dy == 0 {
            return;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            r.left + dx,
            r.top + dy,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

#[cfg(not(windows))]
fn pin_now(_: &Window, _: Point<Pixels>) {}
