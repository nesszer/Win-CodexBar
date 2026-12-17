//! The float bar: an always-on-top strip of usage pills, ported from the
//! Tauri shell's FloatBar.tsx / FloatBar.css and floatbar/window.rs. It reads
//! the same float_bar_* settings. Ported: provider filter and order, weekly
//! lanes, warn/crit tones from the usage thresholds, used-or-left labels,
//! inline reset, horizontal and vertical layout, scale, opacity, dark text,
//! click-through, dragging by the handle, and sizing the window to content.
//! Not ported: the taskbar style, position memory and the cost pill.

use gpui::{
    App, Context, FontWeight, Hsla, MouseButton, Pixels, SharedString, Window,
    WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, canvas, div,
    point, prelude::*, px, rgb, rgba, size, svg,
};

use codexbar::core::ProviderId;
use codexbar::settings::Settings;

use crate::model::{Lane, Provider, RateWindow, SESSION_MINUTES, WEEK_MINUTES};

/// Window padding around the content (floatbar/window.rs sizes to content + 8).
const PAD: f32 = 4.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tone {
    Ok,
    Warn,
    Crit,
}

struct Segment {
    label: String,
    reset: Option<String>,
}

struct Pill {
    id: String,
    tone: Tone,
    segments: Vec<Segment>,
}

/// Remaining-% tone for one window (FloatBar.tsx `toneFor`).
fn tone_for(w: &RateWindow, id: Option<ProviderId>, lane: &str, s: &Settings) -> Tone {
    if w.informational {
        return Tone::Ok;
    }
    let (high, critical) = match id {
        Some(id) => {
            let t = s.usage_thresholds(id, lane);
            (t.high, t.critical)
        }
        None => (70.0, 90.0),
    };
    let remaining = (100.0 - w.used).clamp(0.0, 100.0);
    if w.exhausted || remaining <= 100.0 - critical {
        Tone::Crit
    } else if remaining <= 100.0 - high {
        Tone::Warn
    } else {
        Tone::Ok
    }
}

/// "Resets in 2h 10m" -> "2h 10m" (FloatBar.tsx `inlineResetTime`).
fn inline_reset(w: &RateWindow) -> Option<String> {
    let r = w.reset.as_deref()?.trim();
    let r = r
        .strip_prefix("Resets in ")
        .or_else(|| r.strip_prefix("Resets "))
        .unwrap_or(r);
    (!r.is_empty()).then(|| r.to_string())
}

fn label_for(w: &RateWindow, s: &Settings) -> String {
    if w.informational {
        return w.reset.clone().unwrap_or_else(|| "–".into());
    }
    let pct = if s.show_as_used {
        w.used
    } else {
        100.0 - w.used
    };
    format!("{}%", pct.clamp(0.0, 100.0).round())
}

/// The windows a pill shows (FloatBar.tsx `pillMetrics`): with weekly on,
/// the session and weekly lanes plus the most constrained scoped weekly
/// extra; otherwise the selected metric (the first visible window).
fn metrics(p: &Provider, s: &Settings) -> Vec<(RateWindow, &'static str)> {
    let visible = || p.windows.iter().filter(|(_, w, _)| !w.hidden);
    if s.float_bar_show_weekly {
        let session = visible().find(|(_, w, lane)| {
            *lane == Lane::Primary && !w.informational && w.minutes == Some(SESSION_MINUTES)
        });
        let weekly = visible().find(|(_, w, lane)| {
            *lane == Lane::Secondary && !w.informational && w.minutes == Some(WEEK_MINUTES)
        });
        if let (Some(a), Some(b)) = (session, weekly) {
            let mut out = vec![(a.1.clone(), "session"), (b.1.clone(), "weekly")];
            // selectClaudeScopedWeekly: exhausted first, then the most used.
            let scoped = visible()
                .filter(|(_, w, lane)| {
                    *lane == Lane::Extra
                        && !w.informational
                        && w.minutes == Some(WEEK_MINUTES)
                        && w.extra_id
                            .as_deref()
                            .is_some_and(|id| id.starts_with("claude-weekly-scoped-"))
                })
                .max_by(|a, b| {
                    (a.1.exhausted, a.1.used)
                        .partial_cmp(&(b.1.exhausted, b.1.used))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            if let Some(x) = scoped {
                out.push((x.1.clone(), "weekly"));
            }
            return out;
        }
    }
    visible()
        .next()
        .map(|(_, w, lane)| {
            let kind = if *lane == Lane::Primary {
                "session"
            } else {
                "weekly"
            };
            vec![(w.clone(), kind)]
        })
        .unwrap_or_default()
}

fn pills(providers: &[Provider], s: &Settings) -> Vec<Pill> {
    let mut shown: Vec<&Provider> = providers
        .iter()
        .filter(|p| s.enabled_providers.is_empty() || s.enabled_providers.contains(&p.id))
        .filter(|p| s.float_bar_provider_ids.is_empty() || s.float_bar_provider_ids.contains(&p.id))
        .collect();
    if s.float_bar_use_provider_order {
        let rank = |id: &str| {
            s.provider_order
                .iter()
                .position(|o| o == id)
                .unwrap_or(usize::MAX)
        };
        shown.sort_by_key(|p| rank(&p.id));
    } else {
        let used = |p: &Provider| {
            p.windows
                .iter()
                .find(|(_, w, _)| !w.hidden)
                .map_or(-1.0, |(_, w, _)| w.used)
        };
        shown.sort_by(|a, b| used(b).total_cmp(&used(a)));
    }
    shown
        .into_iter()
        .map(|p| {
            let id = ProviderId::from_cli_name(&p.id);
            if p.error.is_some() {
                return Pill {
                    id: p.id.clone(),
                    tone: Tone::Crit,
                    segments: vec![Segment {
                        label: "!".into(),
                        reset: None,
                    }],
                };
            }
            let mut tone = Tone::Ok;
            let segments = metrics(p, s)
                .into_iter()
                .map(|(w, lane)| {
                    let t = tone_for(&w, id, lane, s);
                    if t as u8 > tone as u8 {
                        tone = t;
                    }
                    Segment {
                        label: label_for(&w, s),
                        reset: s
                            .float_bar_show_reset_inline
                            .then(|| inline_reset(&w))
                            .flatten(),
                    }
                })
                .collect();
            Pill {
                id: p.id.clone(),
                tone,
                segments,
            }
        })
        .collect()
}

pub struct FloatBar {
    settings: Settings,
}

impl FloatBar {
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.settings = Settings::load();
        cx.notify();
    }
}

fn hex_alpha(color: u32, alpha: f32) -> Hsla {
    rgba((color << 8) | (alpha * 255.0).round() as u32).into()
}

impl Render for FloatBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        let k = f32::from(s.float_bar_scale.clamp(75, 200)) / 100.0;
        let vertical = s.float_bar_orientation == "vertical";
        let light = s.float_bar_dark_text;
        let text = if light {
            hex_alpha(0x14161a, 0.95)
        } else {
            hex_alpha(0xffffff, 0.95)
        };
        let pill_bg = if light {
            hex_alpha(0xffffff, 0.55)
        } else {
            hex_alpha(0xffffff, 0.08)
        };
        let (warn, crit) = if light {
            ((0xb45309, 0x92400e), (0xb91c1c, 0x991b1b))
        } else {
            ((0xf59e0b, 0xfbbf24), (0xef4444, 0xfca5a5))
        };
        let providers = crate::store(cx).read(cx).providers.clone();

        // FloatBar.css: 1 px dots (white .7) on a 3 x 4 px grid, scaled.
        let dot = hex_alpha(if light { 0x14161a } else { 0xffffff }, 0.7);
        let rows = (0..4).map(|_| {
            div().flex().children((0..3).map(|_| {
                div()
                    .w(px(3.0 * k))
                    .h(px(4.0 * k))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(2.0)).rounded_full().bg(dot))
            }))
        });
        let handle = div()
            .id("floatbar-handle")
            .flex_none()
            .w(px(10.0 * k))
            .h(px(16.0 * k))
            .rounded_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .bg(hex_alpha(if light { 0x14161a } else { 0xffffff }, 0.10))
            .children(rows)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move());

        let pill_views = pills(&providers, s).into_iter().map(|p| {
            let (border, color): (Hsla, Hsla) = match p.tone {
                Tone::Ok => (rgb(crate::accent(&p.id)).into(), text),
                Tone::Warn => (rgb(warn.0).into(), rgb(warn.1).into()),
                Tone::Crit => (rgb(crit.0).into(), rgb(crit.1).into()),
            };
            let mut pill = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(3.0 * k))
                .px(px(5.0 * k))
                .py(px(1.0 * k))
                .min_h(px(16.0 * k))
                .rounded_full()
                .bg(pill_bg)
                .border_1()
                .border_color(border)
                .text_color(color);
            if vertical {
                pill = pill.flex_col();
            }
            if crate::has_icon(&p.id) {
                pill = pill.child(
                    svg()
                        .path(SharedString::from(format!("icons/{}.svg", p.id)))
                        .size(px(11.0 * k))
                        .flex_none()
                        .text_color(rgb(crate::accent(&p.id))),
                );
            }
            let count = p.segments.len();
            for (i, seg) in p.segments.into_iter().enumerate() {
                let mut part = div()
                    .flex()
                    .items_center()
                    .gap(px(4.0 * k))
                    .child(seg.label);
                if let Some(r) = seg.reset {
                    part = part.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0 * k))
                            .opacity(0.72)
                            .child(
                                svg()
                                    .path("icons/reset.svg")
                                    .size(px(10.0 * k))
                                    .text_color(color),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0 * k * 0.86))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(r),
                            ),
                    );
                }
                pill = pill.child(part);
                if i + 1 < count {
                    let divider = if vertical {
                        div().h(px(1.0)).w(px(10.0 * k))
                    } else {
                        div().w(px(1.0)).h(px(10.0 * k)).my(px(1.0 * k))
                    };
                    pill = pill.child(divider.bg(color).opacity(0.35));
                }
            }
            pill
        });

        // Size the window to the content each frame it changes.
        let viewport = window.viewport_size();
        let measure = canvas(
            move |bounds, window, _| {
                let want = size(
                    bounds.size.width + px(2.0 * PAD),
                    bounds.size.height + px(2.0 * PAD),
                );
                let off = |a: Pixels, b: Pixels| (f32::from(a) - f32::from(b)).abs() > 1.0;
                if off(want.width, viewport.width) || off(want.height, viewport.height) {
                    window.resize(want);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        let mut content = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(if vertical { 3.0 } else { 4.0 } * k))
            .font_family(crate::FONT)
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(10.0 * k))
            .line_height(px(10.0 * k))
            .text_color(text)
            .child(handle)
            .children(pill_views)
            .child(measure);
        if vertical {
            content = content.flex_col();
        }

        div()
            .size_full()
            .p(px(PAD))
            .flex()
            .items_start()
            .opacity(f32::from(s.float_bar_opacity.clamp(30, 100)) / 100.0)
            .child(content)
    }
}

pub struct FloatBarWindow(pub Option<WindowHandle<FloatBar>>);
impl gpui::Global for FloatBarWindow {}

fn origin(w: f32, cx: &App) -> gpui::Point<Pixels> {
    if let Some(p) = crate::proof_origin() {
        return p;
    }
    match cx.primary_display() {
        Some(d) => {
            let b = d.bounds();
            point(
                b.origin.x + (b.size.width - px(w)) / 2.0,
                b.origin.y + px(8.0),
            )
        }
        None => point(px(0.0), px(0.0)),
    }
}

/// Topmost, no taskbar button, never takes focus; click-through when set.
#[cfg(windows)]
fn set_native_styles(window: &Window, click_through: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TRANSPARENT,
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(h) = handle.as_raw() else {
        return;
    };
    let hwnd = HWND(h.hwnd.get() as *mut core::ffi::c_void);
    unsafe {
        let mut ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) | WS_EX_NOACTIVATE.0 as isize;
        let through = (WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0) as isize;
        if click_through {
            ex |= through;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex);
    }
}

#[cfg(not(windows))]
fn set_native_styles(_: &Window, _: bool) {}

pub fn is_open(cx: &App) -> bool {
    cx.try_global::<FloatBarWindow>()
        .is_some_and(|f| f.0.is_some())
}

/// The window opens asynchronously; this guards against a double open.
struct Opening(bool);
impl gpui::Global for Opening {}

pub fn open(cx: &mut App) {
    if is_open(cx) || cx.try_global::<Opening>().is_some_and(|o| o.0) {
        return;
    }
    cx.set_global(Opening(true));
    let settings = Settings::load();
    let vertical = settings.float_bar_orientation == "vertical";
    let k = f32::from(settings.float_bar_scale.clamp(75, 200)) / 100.0;
    let (w, h) = if vertical {
        (80.0, 280.0)
    } else {
        (360.0 * k, 36.0 * k)
    };
    let bounds = gpui::Bounds::new(origin(w, cx), size(px(w), px(h)));
    let click_through = settings.float_bar_click_through;
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            show: true,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            ..Default::default()
        },
        move |window, cx| {
            set_native_styles(window, click_through);
            cx.new(|cx| {
                cx.observe(&crate::store(cx), |this: &mut FloatBar, _, cx| {
                    this.reload(cx)
                })
                .detach();
                FloatBar { settings }
            })
        },
    );
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            cx.set_global(Opening(false));
            match opened {
                Ok(handle) => cx.set_global(FloatBarWindow(Some(handle))),
                Err(e) => eprintln!("floatbar: {e:#}"),
            }
        })
    })
    .detach();
}

pub fn close(cx: &mut App) {
    if let Some(handle) = cx.try_global::<FloatBarWindow>().and_then(|f| f.0) {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    cx.set_global(FloatBarWindow(None));
}

/// Tray menu "Float bar": flip float_bar_enabled, save it, show or hide.
pub fn toggle(cx: &mut App) {
    let mut settings = Settings::load();
    settings.float_bar_enabled = !is_open(cx);
    if let Err(e) = settings.save() {
        eprintln!("floatbar: save settings: {e:#}");
    }
    if settings.float_bar_enabled {
        open(cx);
    } else {
        close(cx);
    }
}
