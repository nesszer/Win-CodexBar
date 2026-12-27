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
