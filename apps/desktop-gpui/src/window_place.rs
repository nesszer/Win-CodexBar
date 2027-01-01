//! Puts a title-bar-less window exactly where it was asked to open.
//!
//! gpui_platform_windows 0.3.0 opens such a window half its border height
//! too high (calculate_window_rect takes a top border the window does not
//! have), while the origin it reports on a move is the real client top.
//! A saved position therefore came back 4 px higher on each restore.

use gpui::{App, Pixels, Point, Window};

/// After the window is placed, moves it so its client area starts at `want`.
/// Runs outside the update: gpui drops a move reported while the app is borrowed.
pub fn pin_origin(window: &Window, want: Point<Pixels>, cx: &mut App) {
    pin_origin_at_scale(window, window.scale_factor(), want, cx);
}

/// Like `pin_origin`, but converts `want` with `scale` instead of the window's
/// current scale factor (a hidden window can still report another display's DPI).
pub fn pin_origin_at_scale(window: &Window, scale: f32, want: Point<Pixels>, cx: &mut App) {
    let Some(hwnd) = raw_hwnd(window) else {
        return;
    };
    cx.spawn(async move |_| pin_now(hwnd, scale, want)).detach();
}

/// Moves the window now. Call it outside an update.
#[cfg(windows)]
pub fn pin_now(hwnd: isize, s: f32, want: Point<Pixels>) {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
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
pub fn pin_now(_: isize, _: f32, _: Point<Pixels>) {}

/// The window's HWND as an integer, so a task can use it after the window
/// update ends (Win32 calls that send messages must run outside an update).
#[cfg(windows)]
pub fn raw_hwnd(window: &Window) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

#[cfg(not(windows))]
pub fn raw_hwnd(_: &Window) -> Option<isize> {
    None
}

/// Sets the content scale of the window. Call it outside an update: GPUI drops
/// callbacks while the app is borrowed. No-op off Windows.
pub fn set_content_scale(hwnd: isize, zoom: f32) {
    #[cfg(windows)]
    gpui_platform_windows::set_content_scale(hwnd, zoom);
    #[cfg(not(windows))]
    let _ = (hwnd, zoom);
}

/// The content scale applied to the window right now (1.0 off Windows or without an HWND).
pub fn content_scale(window: &Window) -> f32 {
    #[cfg(windows)]
    if let Some(hwnd) = raw_hwnd(window) {
        return gpui_platform_windows::content_scale(hwnd);
    }
    let _ = window;
    1.0
}

/// The monitor DPI scale of the window (window.scale_factor() off Windows or without an HWND).
pub fn dpi_scale(window: &Window) -> f32 {
    #[cfg(windows)]
    if let Some(hwnd) = raw_hwnd(window) {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        let hwnd = HWND(hwnd as *mut core::ffi::c_void);
        return unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    }
    window.scale_factor()
}

/// The display Windows says the window is on (None off Windows or without an HWND).
/// Screen units can't answer this: displays with different scales can overlap in them.
pub fn window_display_id(window: &Window) -> Option<gpui::DisplayId> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
        let hwnd = HWND(raw_hwnd(window)? as *mut core::ffi::c_void);
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        (!monitor.is_invalid()).then(|| gpui::DisplayId::new(monitor.0 as u64))
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// The monitor rectangle of a display in physical pixels: x, y, width, height
/// (None off Windows or on failure).
pub fn display_rect(id: gpui::DisplayId) -> Option<(i32, i32, i32, i32)> {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
        let monitor = HMONITOR(u64::from(id) as *mut core::ffi::c_void);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return None;
        }
        let r = info.rcMonitor;
        Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        None
    }
}

/// The monitor origin of a display in physical pixels (None off Windows or on failure).
pub fn display_origin(id: gpui::DisplayId) -> Option<(i32, i32)> {
    display_rect(id).map(|(x, y, _, _)| (x, y))
}

/// The DPI scale of a display (None off Windows or when the display is gone).
pub fn display_dpi_scale(id: gpui::DisplayId) -> Option<f32> {
    #[cfg(windows)]
    {
        use windows::Win32::Graphics::Gdi::HMONITOR;
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        let monitor = HMONITOR(u64::from(id) as *mut core::ffi::c_void);
        let (mut x, mut y) = (0, 0);
        unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }.ok()?;
        Some(x as f32 / 96.0)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        None
    }
}

/// Shows a hidden window without activating it, with its client area at
/// `x, y` and `w` x `h` (physical pixels), on top of the topmost band.
#[cfg(windows)]
pub fn show_at(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Gdi::ClientToScreen;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetWindowRect, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
        SWP_SHOWWINDOW, SetWindowPos,
    };
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    unsafe {
        // Move while hidden first: on a display with another DPI, Windows resizes the
        // window during the move, which would undo the size set below.
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let (mut wr, mut cr, mut client) = (RECT::default(), RECT::default(), POINT::default());
        if GetWindowRect(hwnd, &mut wr).is_err()
            || GetClientRect(hwnd, &mut cr).is_err()
            || !ClientToScreen(hwnd, &mut client).as_bool()
        {
            return;
        }
        // The frame around the client area (none for a WS_POPUP window, but
        // measured rather than assumed).
        let (left, top) = (client.x - wr.left, client.y - wr.top);
        let extra_w = (wr.right - wr.left) - (cr.right - cr.left);
        let extra_h = (wr.bottom - wr.top) - (cr.bottom - cr.top);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x - left,
            y - top,
            w + extra_w,
            h + extra_h,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
    }
}

#[cfg(not(windows))]
pub fn show_at(_: isize, _: i32, _: i32, _: i32, _: i32) {}

/// Hides a window and keeps it (its swap chain and glyph atlas) for reuse.
#[cfg(windows)]
pub fn hide(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindow};
    unsafe {
        let _ = ShowWindow(HWND(hwnd as *mut core::ffi::c_void), SW_HIDE);
    }
}

#[cfg(not(windows))]
pub fn hide(_: isize) {}
