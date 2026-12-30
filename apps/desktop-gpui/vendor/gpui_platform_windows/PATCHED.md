# Patched gpui_platform_windows 0.3.0

Upstream 0.3.0 doesn't implement `PlatformWindow::frame_waker`, so its vsync thread wakes at every vblank and invalidates every window even when nothing changed. An idle visible window costs about 60 wakeups and redraw requests a second.

This copy implements `frame_waker` and `schedule_frame`: each window has a `frame_wanted` flag that GPUI sets when it has frame demand, the vsync thread invalidates only windows with the flag set, and it sleeps (up to 250 ms) while no window wants a frame. Deferred re-entrant draws set the flag again.

`WindowKind::PopUp` windows are created with `WS_POPUP` instead of style 0. Windows turns style 0 into an overlapped window with a caption, and DWM then draws a light line along the window's top edge (seen on the float bar).

Every change is marked "CodexBar patch". The first commit that adds this folder is the unchanged crate, so `git diff` against it shows the whole patch.
- `window.rs` `codexbar_trace` and its calls in `window.rs` and `platform.rs`: launch-timing lines (wall-clock ms) appended to the file named by `CODEXBAR_PAINT_TRACE`; no effect when it is unset.
- `window.rs` `WindowsWindow::new`: a window opened with `show: false` posts itself one forced draw, so its first frame is ready before it is shown (Settings opens hidden and shows after that frame).
- `window.rs` `WindowsWindow::new`: a `WindowKind::PopUp` window opened with `show: false` gets its asked size at creation. Windows makes a `WS_POPUP` window with default sizes 0x0, so its forced first frame was laid out at 1x1.
- `direct_manipulation.rs` `OnInteraction` and `needs_update`, with `events.rs` `draw_window` and the `wake` in `window.rs` `WindowsWindowState::new`: a touchpad gesture asks for frames until it and its inertia end. Direct Manipulation only advances in `draw_window`, so without this an idle window ignored touchpad scrolling.
- `window.rs` `set_window_placement`: skipped when the window is already visible. CodexBar shows its ready flyout (created with `show: false`) itself with `SetWindowPos`; without this, the first `activate` moved it back to its creation rect.
- `window.rs` `WindowsWindowState::content_scale`, `apply_content_scale` (exported as `set_content_scale`), `events.rs` `handle_dpi_changed_msg`, `handle_move_msg` and `handle_size_change`: per-window content scale multiplied into `scale_factor` so the whole panel (layout, text, mouse, IME, resize) follows a zoom without changing panel pixel values; display-bounds comparisons convert with `content_scale`.
- `events.rs` `handle_dpi_changed_msg` and `refresh_origin`: after a DPI change the origin is refreshed from the real client top-left at the new scale, because Windows sends no `WM_MOVE` when the position does not change.
- `window.rs` `content_scale_for_hwnd` (exported as `content_scale`): reads the content scale currently applied to a window (1.0 when the HWND is unknown), so callers can convert window bounds to screen units without tracking the applied zoom themselves.
