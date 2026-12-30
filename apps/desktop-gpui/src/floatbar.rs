//! The float bar: an always-on-top strip of usage pills, ported from the
//! Tauri shell's FloatBar.tsx / FloatBar.css and floatbar/window.rs. It reads
//! the same float_bar_* settings. Ported: provider filter and order, weekly
//! lanes, warn/crit tones from the usage thresholds, used-or-left labels,
//! inline reset, horizontal and vertical layout, scale, opacity, dark text,
//! click-through, dragging by the handle, and sizing the window to content.
//! Also ported: the taskbar style (light glass, FloatBar.css), position memory
//! (floatbar-position.json in the settings folder: restored on open, written
//! after a user move) and the cost pill (today and period cost per provider,
//! float_bar_show_cost). The cost pill also has Tauri's estimate tag (on every
//! pill) and a hover tooltip ("Provider: Today ... / period ... (estimate)"),
//! drawn by a small CostTooltip view.

use crate::KeyboardFocus;
use gpui::{
    App, Context, FontWeight, Hsla, MouseButton, Pixels, Render, Role, SharedString, Window,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowHandle, WindowKind,
    WindowOptions, canvas, div, point, prelude::*, px, rgb, rgba, size, svg,
};

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use codexbar::core::ProviderId;
use codexbar::cost_reporting_period::CostReportingPeriod;
use codexbar::local_usage_summary::{ProviderLocalUsageSummary, load_provider_local_usage_summary};
use codexbar::locale::provider_text::localize_provider_text;
use codexbar::locale::{LocaleKey, format_locale, get_text};
use codexbar::settings::{Language, Settings};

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
    if w.informational {
        return None;
    }
    let r = w.reset.as_deref()?.trim();
    let r = r
        .strip_prefix("Resets in ")
        .or_else(|| r.strip_prefix("Resets "))
        .unwrap_or(r);
    (!r.is_empty()).then(|| r.to_string())
}

/// Inline reset text from the absolute reset time, like FloatBar.tsx `inlineResetTime`.
fn inline_reset_at(
    w: &RateWindow,
    s: &Settings,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<String> {
    if w.informational {
        return None;
    }
    let target = w.resets_at?;
    if s.reset_time_relative {
        let secs = (target - now).num_milliseconds() as f64 / 1000.0;
        Some(
            crate::model::duration_countdown(secs, s.ui_language).unwrap_or_else(|| {
                if s.ui_language == Language::English {
                    "now".to_string()
                } else {
                    get_text(s.ui_language, LocaleKey::ProviderTextResetsNow).to_string()
                }
            }),
        )
    } else {
        Some(crate::model::absolute_reset(target, now, s.ui_language))
    }
}

fn label_for(w: &RateWindow, s: &Settings) -> String {
    if w.informational {
        return w.reset.as_deref().map_or_else(
            || "–".into(),
            |text| localize_provider_text(text, s.ui_language),
        );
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
    let first = visible().next();
    // A missing session is a placeholder, not the provider's selected quota.
    // Prefer the measured weekly lane, while keeping other informational
    // headlines (for example balances) and an unavailable-only pill intact.
    let selected = first.and_then(|entry| {
        let w = &entry.1;
        if w.informational
            && w.minutes == Some(SESSION_MINUTES)
            && w.reset.as_deref() == Some("No active 5h session")
        {
            visible()
                .find(|(_, w, lane)| {
                    *lane == Lane::Secondary
                        && !w.informational
                        && w.usage_known
                        && w.minutes == Some(WEEK_MINUTES)
                })
                .or(first)
        } else {
            first
        }
    });
    selected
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

/// The providers the float bar shows, in display order.
fn visible<'a>(providers: &'a [Provider], s: &Settings) -> Vec<&'a Provider> {
    let mut shown: Vec<&'a Provider> = providers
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
}

fn pills(providers: &[Provider], s: &Settings) -> Vec<Pill> {
    pills_at(providers, s, chrono::Utc::now())
}

fn pills_at(providers: &[Provider], s: &Settings, now: chrono::DateTime<chrono::Utc>) -> Vec<Pill> {
    visible(providers, s)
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
            let shown = metrics(p, s);
            // Only the headline gives way to the balance (FloatBar.tsx `showBalance`).
            if let Some(balance) = p.balance()
                && (p.windows.is_empty() || matches!(shown.as_slice(), [(_, "session")]))
            {
                return Pill {
                    id: p.id.clone(),
                    tone: shown
                        .first()
                        .map_or(Tone::Ok, |(w, lane)| tone_for(w, id, lane, s)),
                    segments: vec![Segment {
                        label: balance.to_string(),
                        reset: None,
                    }],
                };
            }
            let mut tone = Tone::Ok;
            let segments = shown
                .into_iter()
                .map(|(w, lane)| {
                    let t = tone_for(&w, id, lane, s);
                    if t as u8 > tone as u8 {
                        tone = t;
                    }
                    let reset = if s.float_bar_show_reset_inline {
                        inline_reset_at(&w, s, now).or_else(|| {
                            (!w.description_is_detail)
                                .then(|| inline_reset(&w))
                                .flatten()
                        })
                    } else {
                        None
                    };
                    Segment {
                        label: label_for(&w, s),
                        reset,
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

/// One cost pill: the labelled amounts for one provider.
struct CostPill {
    id: String,
    name: String,
    items: Vec<String>,
}

/// The cost pills (FloatBar.tsx): one per visible provider with local cost
/// data, only with float_bar_show_cost. The amounts come from the provider's
/// local usage summary, as in the Tauri float bar.
fn cost_pills(
    shown: &[&Provider],
    s: &Settings,
    usage: &HashMap<String, ProviderLocalUsageSummary>,
) -> Vec<CostPill> {
    if !s.float_bar_show_cost {
        return Vec::new();
    }
    shown
        .iter()
        .filter_map(|p| {
            let summary = usage.get(&p.id)?;
            let mut items = Vec::new();
            if let Some(today) = summary.today_cost {
                items.push(format!(
                    "{} {}",
                    get_text(s.ui_language, LocaleKey::PanelToday),
                    cost_money(today, summary.today_cost_is_lower_bound())
                ));
            }
            if let Some(period) = summary.period_cost {
                items.push(format!(
                    "{} {}",
                    period_label(&summary.reporting_period, s.ui_language),
                    cost_money(period, summary.period_cost_is_lower_bound())
                ));
            }
            if items.is_empty() {
                return None;
            }
            Some(CostPill {
                id: p.id.clone(),
                name: p.name.clone(),
                items,
            })
        })
        .collect()
}

/// The cost pill's hover text (FloatBar.tsx): "{name}: {items joined ' / '} ({estimate})".
fn cost_tooltip(name: &str, items: &[String], estimate: &str) -> String {
    format!("{name}: {} ({estimate})", items.join(" / "))
}

/// The cost pill's hover tooltip view: the pill text in the pill's colours, inverted.
struct CostTooltip {
    text: SharedString,
    bg: Hsla,
    fg: Hsla,
}

impl Render for CostTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(4.0))
            .bg(self.bg)
            .text_color(self.fg)
            .text_size(px(11.0))
            .child(self.text.clone())
    }
}

/// The short period name (costPeriodShortLabel in FloatBar.tsx) for a reporting
/// period; "month" and "30d" are the seeded spellings.
pub(crate) fn period_label(raw: &str, lang: Language) -> String {
    let days = |n: &str| format_locale(lang, LocaleKey::CostPeriodShortDays, &[n]);
    let key = match (raw, CostReportingPeriod::parse(raw)) {
        ("month", _) | (_, Some(CostReportingPeriod::MonthToDate)) => {
            LocaleKey::CostPeriodShortMonthToDate
        }
        (_, Some(CostReportingPeriod::AllAvailable)) => LocaleKey::CostPeriodShortAll,
        (_, Some(CostReportingPeriod::Rolling(n))) => return days(&n.to_string()),
        (_, None) => {
            return match raw.strip_suffix('d') {
                Some(n) if n.parse::<u32>().is_ok() => days(n),
                _ => raw.to_string(),
            };
        }
    };
    get_text(lang, key)
}

/// A USD amount from a partial scan or unpriced requests is a floor, so it
/// gets the same leading "≥" as the token figures (#5458).
fn cost_money(v: f64, lower_bound: bool) -> String {
    let mark = if lower_bound { "\u{2265}" } else { "" };
    format!("{mark}{}", money(Some(v), "USD"))
}

/// "$1,234.50" for USD (or no code), "EUR 3.00" otherwise; a dash when there
/// is no finite number.
fn money(v: Option<f64>, code: &str) -> String {
    let Some(v) = v.filter(|v| v.is_finite()) else {
        return "\u{2014}".into();
    };
    let cents = (v.abs() * 100.0).round() as u64;
    let sign = if v < 0.0 && cents > 0 { "-" } else { "" };
    let body = format!("{}.{:02}", group(cents / 100), cents % 100);
    if code.is_empty() || code.eq_ignore_ascii_case("USD") {
        let sym = "$";
        format!("{sign}{sym}{body}")
    } else {
        format!("{sign}{code} {body}")
    }
}

/// Thousands separators: 1234567 -> "1,234,567".
fn group(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub struct FloatBar {
    settings: Settings,
    /// Local usage summaries by provider id, loaded off the UI thread.
    local_usage: HashMap<String, ProviderLocalUsageSummary>,
    /// When the window opened; moves inside SETTLE are not the user's.
    opened_at: Instant,
    last_origin: Option<(f32, f32)>,
    /// Counts moves so only the last one of a burst is written.
    save_gen: u64,
    _bounds: Option<gpui::Subscription>,
    /// Settings loads started, for the reload-count tests.
    #[cfg(test)]
    settings_loads: usize,
    /// Usage scans started, for the reload-count tests.
    #[cfg(test)]
    usage_loads: usize,
    /// One settings load or usage scan runs at a time. A change that arrives
    /// meanwhile sets the matching "changed again" flag, and one more runs after.
    settings_loading: bool,
    settings_changed_again: bool,
    usage_loading: bool,
    usage_changed_again: bool,
    /// Repaints every 60 s while the inline reset countdown is on.
    _tick: gpui::Task<()>,
}

impl FloatBar {
    /// Starts the 60 s repaint loop; it ends when the view is dropped.
    fn tick_task(cx: &mut Context<Self>) -> gpui::Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(60))
                    .await;
                if this
                    .update(cx, |this, cx| {
                        if this.settings.float_bar_show_reset_inline {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Remembers where the user moved the bar (floatbar/placement.rs: only
    /// user-driven moves persist). Size-only changes are skipped.
    fn on_bounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::proof_origin().is_some() {
            return;
        }
        let b = window.bounds();
        let now = (f32::from(b.origin.x), f32::from(b.origin.y));
        if self.opened_at.elapsed() < SETTLE {
            self.last_origin = Some(now);
            return;
        }
        if self.last_origin == Some(now) {
            return;
        }
        self.last_origin = Some(now);
        self.save_gen += 1;
        let ticket = self.save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DEBOUNCE).await;
            this.update(cx, |this, _| {
                if this.save_gen == ticket {
                    save_saved(now.0, now.1);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Re-reads settings off the UI thread (Settings::load reads and decrypts
    /// settings.json; this runs on every store change), then redraws. A call
    /// while a load runs is applied by one more load after it.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.settings_loading {
            self.settings_changed_again = true;
            return;
        }
        self.settings_loading = true;
        #[cfg(test)]
        {
            self.settings_loads += 1;
        }
        cx.spawn(async move |this, cx| {
            let settings = cx
                .background_executor()
                .spawn(async { Settings::load() })
                .await;
            this.update(cx, |this, cx| {
                this.settings_loading = false;
                this.settings = settings;
                this.load_local_usage(cx);
                cx.notify();
                if std::mem::take(&mut this.settings_changed_again) {
                    this.reload(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Loads each visible provider's local usage summary on the background
    /// executor (FloatBar.tsx getProviderLocalUsageSummary), only with
    /// float_bar_show_cost.
    fn load_local_usage(&mut self, cx: &mut Context<Self>) {
        if !self.settings.float_bar_show_cost {
            self.local_usage.clear();
            return;
        }
        if !self.settings.cost_usage_enabled {
            // Don't leave the old amounts up until a running scan ends.
            self.local_usage.clear();
        }
        if self.usage_loading {
            self.usage_changed_again = true;
            return;
        }
        self.usage_loading = true;
        #[cfg(test)]
        {
            self.usage_loads += 1;
        }
        let providers = crate::store(cx).read(cx).providers.clone();
        let ids: Vec<String> = visible(&providers, &self.settings)
            .iter()
            .map(|p| p.id.clone())
            .collect();
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    ids.into_iter()
                        .filter_map(|id| load_provider_local_usage_summary(&id).map(|s| (id, s)))
                        .collect::<HashMap<_, _>>()
                })
                .await;
            this.update(cx, |this, cx| this.finish_local_usage(loaded, cx))
                .ok();
        })
        .detach();
    }

    /// Takes a finished scan's amounts, unless cost was turned off while it ran.
    fn finish_local_usage(
        &mut self,
        loaded: HashMap<String, ProviderLocalUsageSummary>,
        cx: &mut Context<Self>,
    ) {
        self.usage_loading = false;
        if self.settings.float_bar_show_cost && self.settings.cost_usage_enabled {
            self.local_usage = loaded;
        } else {
            self.local_usage.clear();
        }
        cx.notify();
        if std::mem::take(&mut self.usage_changed_again) {
            self.load_local_usage(cx);
        }
    }
}

/// Colours for the three looks. The taskbar style is the light glass of
/// FloatBar.css; otherwise float_bar_dark_text picks dark ink, else light ink.
struct Palette {
    text: Hsla,
    pill_bg: Hsla,
    ink: u32,
    warn: (u32, u32),
    crit: (u32, u32),
}

fn palette(s: &Settings) -> Palette {
    const LIGHT_WARN: (u32, u32) = (0xb45309, 0x92400e);
    const LIGHT_CRIT: (u32, u32) = (0xb91c1c, 0x991b1b);
    if s.float_bar_style == "taskbar" {
        Palette {
            text: hex_alpha(0x182a36, 0.94),
            pill_bg: hex_alpha(0xd5e7f2, 0.74),
            ink: 0x192f3c,
            warn: LIGHT_WARN,
            crit: LIGHT_CRIT,
        }
    } else if s.float_bar_dark_text {
        Palette {
            text: hex_alpha(0x14161a, 0.95),
            pill_bg: hex_alpha(0xffffff, 0.55),
            ink: 0x14161a,
            warn: LIGHT_WARN,
            crit: LIGHT_CRIT,
        }
    } else {
        Palette {
            text: hex_alpha(0xffffff, 0.95),
            pill_bg: hex_alpha(0xffffff, 0.08),
            ink: 0xffffff,
            warn: (0xf59e0b, 0xfbbf24),
            crit: (0xef4444, 0xfca5a5),
        }
    }
}

fn hex_alpha(color: u32, alpha: f32) -> Hsla {
    rgba((color << 8) | (alpha * 255.0).round() as u32).into()
}

#[cfg(test)]
impl FloatBar {
    /// A float bar view with the saved settings and no local usage, for view tests.
    pub(crate) fn for_test(cx: &mut Context<Self>) -> Self {
        let mut settings = Settings::load();
        settings.cost_usage_enabled = false;
        FloatBar {
            settings,
            local_usage: HashMap::new(),
            opened_at: Instant::now(),
            last_origin: None,
            save_gen: 0,
            _bounds: None,
            settings_loads: 0,
            usage_loads: 0,
            settings_loading: false,
            settings_changed_again: false,
            usage_loading: false,
            usage_changed_again: false,
            _tick: Self::tick_task(cx),
        }
    }
}

impl Render for FloatBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        let k = f32::from(s.float_bar_scale.clamp(75, 200)) / 100.0;
        let vertical = s.float_bar_orientation == "vertical";
        let pal = palette(s);
        let (text, pill_bg, warn, crit, ink) = (pal.text, pal.pill_bg, pal.warn, pal.crit, pal.ink);
        let providers = crate::store(cx).read(cx).providers.clone();

        // FloatBar.css: 1 px dots (white .7) on a 3 x 4 px grid, scaled.
        let dot = hex_alpha(ink, 0.7);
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
            .role(Role::Button)
            .aria_label(get_text(
                self.settings.ui_language,
                LocaleKey::FloatBarMoveHandle,
            ))
            .flex_none()
            .w(px(10.0 * k))
            .h(px(16.0 * k))
            .rounded_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .bg(hex_alpha(ink, 0.10))
            .children(rows)
            // GPUI's Windows backend has no start_window_move; a Drag area hit-tests
            // as the caption, so Windows runs its own move loop from the handle.
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                if !cfg!(windows) {
                    window.start_window_move();
                }
            });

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

        // Cost pills (float_bar_show_cost): accent border, like the usage pills.
        let cost_views = cost_pills(&visible(&providers, s), s, &self.local_usage)
            .into_iter()
            .map(|c| {
                let border: Hsla = rgb(crate::accent(&c.id)).into();
                let estimate =
                    get_text(self.settings.ui_language, LocaleKey::OverviewSpendEstimate);
                let tip = SharedString::from(cost_tooltip(&c.name, &c.items, &estimate));
                let tip_fg: Hsla = rgb(crate::theme::current().bg).into();
                let mut pill = div()
                    .id(SharedString::from(format!("cost-pill-{}", c.id)))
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
                    .text_color(text);
                if vertical {
                    pill = pill.flex_col();
                }
                for (i, item) in c.items.into_iter().enumerate() {
                    if i > 0 {
                        pill = pill.child(div().w(px(1.0)).h(px(10.0 * k)).bg(text).opacity(0.35));
                    }
                    pill = pill.child(item);
                }
                // The estimate tag shows on every pill, as in Tauri.
                pill = pill
                    .child(div().w(px(1.0)).h(px(10.0 * k)).bg(text).opacity(0.35))
                    .child(
                        div()
                            .text_size(px(9.0 * k))
                            .opacity(0.6)
                            .child(SharedString::from(estimate)),
                    );
                pill.tooltip(move |_, cx| {
                    let tip = tip.clone();
                    cx.new(|_| CostTooltip {
                        text: tip,
                        bg: text,
                        fg: tip_fg,
                    })
                    .into()
                })
            });

        // Size the window to the content each frame it changes.
        let click_through = s.float_bar_click_through;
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
                    // A resize can drop the native click-through style, as Tauri's resize does.
                    set_native_styles(window, click_through);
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
            .children(cost_views)
            .child(measure);
        if vertical {
            content = content.flex_col();
        }

        div()
            .focus_nav()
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

/// Saved position: floatbar-position.json in the settings folder.
const POSITION_FILE: &str = "floatbar-position.json";
/// Moves in the first seconds after open are the app placing the window.
const SETTLE: Duration = Duration::from_secs(3);
/// A drag writes its final position once it has been still this long.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);

pub(crate) fn saved_path() -> Option<PathBuf> {
    codexbar::settings::config_store_dir().map(|d| d.join(POSITION_FILE))
}

fn parse_saved(raw: &str) -> Option<(f32, f32)> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let x = v.get("x")?.as_f64()? as f32;
    let y = v.get("y")?.as_f64()? as f32;
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

fn load_saved() -> Option<(f32, f32)> {
    parse_saved(&std::fs::read_to_string(saved_path()?).ok()?)
}

/// False when the position could not be written.
pub(crate) fn save_saved(x: f32, y: f32) -> bool {
    let Some(path) = saved_path() else {
        return false;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let body = serde_json::json!({ "x": x, "y": y }).to_string();
    if let Err(e) = codexbar::atomic_file::write_atomic(&path, body.as_bytes()) {
        eprintln!("floatbar: save position: {e:#}");
        return false;
    }
    true
}

/// True when the top-left corner is on a display, so a spot saved on an
/// unplugged monitor is ignored. Minimized windows park far off-screen; those
/// coordinates are never kept.
fn usable_on(x: f32, y: f32, w: f32, h: f32, displays: &[(f32, f32, f32, f32)]) -> bool {
    if x < -10_000.0 || y < -10_000.0 {
        return false;
    }
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    displays
        .iter()
        .any(|&(dx, dy, dw, dh)| cx >= dx && cx < dx + dw && cy >= dy && cy < dy + dh)
}

fn saved_origin(w: f32, h: f32, cx: &App) -> Option<gpui::Point<Pixels>> {
    let (x, y) = load_saved()?;
    let displays: Vec<(f32, f32, f32, f32)> = cx
        .displays()
        .iter()
        .map(|d| {
            let b = d.bounds();
            (
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            )
        })
        .collect();
    usable_on(x, y, w, h, &displays).then(|| point(px(x), px(y)))
}

fn origin(w: f32, h: f32, taskbar: bool, cx: &App) -> gpui::Point<Pixels> {
    if let Some(p) = crate::proof_origin() {
        return p;
    }
    if let Some(p) = saved_origin(w, h, cx) {
        return p;
    }
    match cx.primary_display() {
        Some(d) => {
            let b = d.bounds();
            let y = if taskbar {
                b.origin.y + b.size.height - px(h) - px(8.0)
            } else {
                b.origin.y + px(8.0)
            };
            point(b.origin.x + (b.size.width - px(w)) / 2.0, y)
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
    let taskbar = settings.float_bar_style == "taskbar";
    let bounds = gpui::Bounds::new(origin(w, h, taskbar, cx), size(px(w), px(h)));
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
            crate::window_place::pin_origin(window, bounds.origin, cx);
            let view = cx.new(|cx| {
                cx.observe(&crate::store(cx), |this: &mut FloatBar, _, cx| {
                    this.reload(cx)
                })
                .detach();
                FloatBar {
                    settings,
                    local_usage: HashMap::new(),
                    opened_at: Instant::now(),
                    last_origin: None,
                    save_gen: 0,
                    _bounds: None,
                    #[cfg(test)]
                    settings_loads: 0,
                    #[cfg(test)]
                    usage_loads: 0,
                    settings_loading: false,
                    settings_changed_again: false,
                    usage_loading: false,
                    usage_changed_again: false,
                    _tick: FloatBar::tick_task(cx),
                }
            });
            view.update(cx, |this, cx| {
                this._bounds = Some(
                    cx.observe_window_bounds(window, |this: &mut FloatBar, window, cx| {
                        this.on_bounds(window, cx)
                    }),
                );
                this.load_local_usage(cx);
            });
            view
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
    let enable = !is_open(cx);
    if let Err(e) = Settings::update(|settings| settings.float_bar_enabled = enable) {
        eprintln!("floatbar: save settings: {e:#}");
    }
    if enable {
        open(cx);
    } else {
        close(cx);
    }
}

/// Pill segment labels for one provider, for the value-places tests.
#[cfg(test)]
pub(crate) fn value_place_labels(p: &Provider) -> Vec<String> {
    let s = Settings {
        enabled_providers: std::iter::once(p.id.clone()).collect(),
        ..Settings::default()
    };
    pills(std::slice::from_ref(p), &s)
        .iter()
        .flat_map(|pill| pill.segments.iter().map(|x| x.label.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_session_shows_measured_weekly_quota() {
        use codexbar::core::{ProviderFetchResult, RateWindow, UsageSnapshot};
        let weekly = RateWindow {
            window_minutes: Some(10_080),
            ..RateWindow::new(5.0)
        };
        let usage = UsageSnapshot::new(RateWindow::no_active_session()).with_secondary(weekly);
        let provider = crate::live::to_provider(
            ProviderId::Codex,
            Ok(ProviderFetchResult::new(usage, "oauth")),
            None,
            chrono::Utc::now(),
        );
        for show_weekly in [false, true] {
            let settings = Settings {
                float_bar_show_weekly: show_weekly,
                ..Settings::default()
            };
            let result = pills(std::slice::from_ref(&provider), &settings);
            assert_eq!(result[0].segments[0].label, "95%");
            assert_eq!(metrics(&provider, &settings)[0].1, "weekly");
        }
    }

    #[test]
    fn absent_session_without_weekly_is_localized() {
        use codexbar::core::{ProviderFetchResult, RateWindow, UsageSnapshot};
        let usage = UsageSnapshot::new(RateWindow::no_active_session());
        let provider = crate::live::to_provider(
            ProviderId::Codex,
            Ok(ProviderFetchResult::new(usage, "oauth")),
            None,
            chrono::Utc::now(),
        );
        let settings = Settings {
            ui_language: Language::Chinese,
            float_bar_show_reset_inline: true,
            ..Settings::default()
        };
        let result = pills(&[provider], &settings);
        assert_eq!(
            result[0].segments[0].label,
            get_text(Language::Chinese, LocaleKey::ProviderTextNoActiveSession)
        );
        assert!(result[0].segments[0].reset.is_none());
    }

    #[test]
    fn absent_session_ignores_a_weekly_window_without_a_usage_number() {
        use codexbar::core::{ProviderFetchResult, RateWindow, UsageSnapshot};
        let weekly = RateWindow {
            window_minutes: Some(10_080),
            ..RateWindow::new(0.0)
        }
        .with_usage_known(false);
        let usage = UsageSnapshot::new(RateWindow::no_active_session()).with_secondary(weekly);
        let provider = crate::live::to_provider(
            ProviderId::Codex,
            Ok(ProviderFetchResult::new(usage, "oauth")),
            None,
            chrono::Utc::now(),
        );
        let result = pills(&[provider], &Settings::default());
        assert_eq!(result[0].segments[0].label, "No active 5h session");
    }

    #[test]
    fn cost_pills_follow_the_ui_language_in_settings() {
        use codexbar::core::{ProviderFetchResult, RateWindow, UsageSnapshot};
        use codexbar::locale::{LocaleKey, get_text};
        let headline = RateWindow::informational("$1.00").hidden_on_card();
        let result = ProviderFetchResult::new(UsageSnapshot::new(headline), "web");
        let lumo = crate::live::to_provider(ProviderId::Lumo, Ok(result), None, chrono::Utc::now());
        let summary: ProviderLocalUsageSummary = serde_json::from_value(serde_json::json!({
            "todayCost": 1.5,
            "periodCost": 3.0,
            "reportingPeriod": "month",
            "estimateNote": "",
            "tokenCostUpdatedAtMs": 0
        }))
        .expect("summary");
        let usage = HashMap::from([(lumo.id.clone(), summary)]);
        let s = Settings {
            float_bar_show_cost: true,
            ui_language: Language::Chinese,
            ..Settings::default()
        };
        let pills = cost_pills(&[&lumo], &s, &usage);
        let today = get_text(Language::Chinese, LocaleKey::PanelToday);
        assert!(
            pills[0].items[0].starts_with(&today),
            "{:?}",
            pills[0].items
        );
    }

    fn reset_provider(
        reset: &str,
        resets_at: Option<chrono::DateTime<chrono::Utc>>,
        description_is_detail: bool,
    ) -> Provider {
        use codexbar::core::{ProviderFetchResult, RateWindow as CoreWindow, UsageSnapshot};
        let mut window =
            CoreWindow::with_details(37.0, Some(300), resets_at, Some(reset.to_string()));
        window.description_is_detail = description_is_detail;
        let result = ProviderFetchResult::new(UsageSnapshot::new(window), "test");
        crate::live::to_provider(ProviderId::Codex, Ok(result), None, chrono::Utc::now())
    }

    fn reset_text_for(
        provider: Provider,
        settings: &Settings,
        now: chrono::DateTime<chrono::Utc>,
    ) -> Option<String> {
        let pills = pills_at(&[provider], settings, now);
        pills[0].segments[0].reset.clone()
    }

    fn reset_settings() -> Settings {
        Settings {
            enabled_providers: std::iter::once("codex".to_string()).collect(),
            float_bar_show_reset_inline: true,
            reset_time_relative: true,
            ..Settings::default()
        }
    }

    #[test]
    fn inline_reset_from_resets_at_shows_a_compact_countdown_not_prose() {
        let now = chrono::Utc::now();
        let prose =
            "You have used some of your 5-hour limit, it will fully refresh in 1 hour, 57 minutes.";
        let p = reset_provider(prose, Some(now + chrono::Duration::minutes(117)), false);
        assert_eq!(
            reset_text_for(p, &reset_settings(), now).as_deref(),
            Some("1h 57m")
        );

        let p = reset_provider(prose, Some(now + chrono::Duration::hours(45)), false);
        assert_eq!(
            reset_text_for(p, &reset_settings(), now).as_deref(),
            Some("1d 21h")
        );
    }

    #[test]
    fn inline_reset_clock_mode_shows_only_the_clock_time() {
        let now = chrono::Utc::now();
        let target = now + chrono::Duration::hours(2);
        let p = reset_provider("refresh soon", Some(target), false);
        let settings = Settings {
            reset_time_relative: false,
            ..reset_settings()
        };
        let text = reset_text_for(p, &settings, now).expect("clock time");
        assert_eq!(
            text,
            crate::model::absolute_reset(target, now, Language::English)
        );
        assert!(!text.contains("Resets"));
        assert!(!text.contains("refresh"));
    }

    #[test]
    fn inline_reset_description_detail_has_no_inline_text() {
        let now = chrono::Utc::now();
        let p = reset_provider("Resets in 2h 10m", None, true);
        assert_eq!(reset_text_for(p, &reset_settings(), now), None);
    }

    #[test]
    fn inline_reset_falls_back_to_reset_description_without_resets_at() {
        let now = chrono::Utc::now();
        let p = reset_provider("Resets in 2h 10m", None, false);
        assert_eq!(
            reset_text_for(p, &reset_settings(), now).as_deref(),
            Some("2h 10m")
        );
    }

    #[test]
    fn a_hidden_balance_shows_in_the_pill_instead_of_a_percentage() {
        use codexbar::core::{ProviderFetchResult, RateWindow, UsageSnapshot};
        let headline = RateWindow::informational("$12.34").hidden_on_card();
        let result = ProviderFetchResult::new(UsageSnapshot::new(headline), "web");
        let lumo = crate::live::to_provider(ProviderId::Lumo, Ok(result), None, chrono::Utc::now());
        let s = Settings {
            enabled_providers: std::iter::once(lumo.id.clone()).collect(),
            ..Settings::default()
        };
        let pills = pills(&[lumo], &s);
        let labels: Vec<&str> = pills[0].segments.iter().map(|x| x.label.as_str()).collect();
        assert_eq!(labels, ["$12.34"]);
    }

    #[test]
    fn money_formats_usd_and_other_codes() {
        assert_eq!(money(Some(1234.5), "USD"), "$1,234.50");
        assert_eq!(money(Some(0.0), "USD"), "$0.00");
        assert_eq!(money(Some(-0.5), "USD"), "-$0.50");
        assert_eq!(money(Some(3.0), "EUR"), "EUR 3.00");
        assert_eq!(money(None, "USD"), "\u{2014}");
        assert_eq!(money(Some(f64::NAN), "USD"), "\u{2014}");
    }

    #[test]
    fn cost_money_marks_lower_bound() {
        assert_eq!(cost_money(1234.5, true), "\u{2265}$1,234.50");
        assert_eq!(cost_money(1.0, false), "$1.00");
    }

    #[test]
    fn saved_position_parses_and_rejects_bad_input() {
        assert_eq!(parse_saved(r#"{"x": 10.5, "y": 20}"#), Some((10.5, 20.0)));
        assert_eq!(parse_saved("not json"), None);
        assert_eq!(parse_saved(r#"{"x": 1}"#), None);
    }

    #[test]
    fn saved_position_must_sit_on_a_display() {
        let displays = [(0.0, 0.0, 1920.0, 1080.0), (1920.0, 0.0, 1920.0, 1080.0)];
        assert!(usable_on(100.0, 100.0, 360.0, 36.0, &displays));
        assert!(usable_on(2500.0, 500.0, 360.0, 36.0, &displays));
        assert!(!usable_on(4000.0, 4000.0, 360.0, 36.0, &displays));
        assert!(!usable_on(-32000.0, -32000.0, 360.0, 36.0, &displays));
        assert!(!usable_on(100.0, 100.0, 360.0, 36.0, &[]));
    }

    #[test]
    fn group_inserts_thousands_separators() {
        assert_eq!(group(0), "0");
        assert_eq!(group(999), "999");
        assert_eq!(group(1_234_567), "1,234,567");
    }

    use gpui::{Entity, TestAppContext};

    /// Puts the shared settings back when a test ends, also after a failed assert.
    struct RestoreSettings(Settings);

    impl Drop for RestoreSettings {
        fn drop(&mut self) {
            if let Err(e) = self.0.save() {
                eprintln!("restore settings: {e:#}");
            }
        }
    }

    /// Saves the bar with cost on and cost usage off, so no real log is scanned.
    fn save_cost_bar() -> RestoreSettings {
        let restore = RestoreSettings(Settings::load());
        let mut s = Settings::load();
        s.float_bar_show_cost = true;
        s.cost_usage_enabled = false;
        s.save().expect("settings save");
        restore
    }

    fn save_scale(scale: u8) {
        let mut s = Settings::load();
        s.float_bar_scale = scale;
        s.save().expect("settings save");
    }

    /// The first `n` providers, each with a synthetic headline.
    fn synthetic_providers(n: usize) -> Vec<Provider> {
        use codexbar::core::{ProviderFetchResult, RateWindow, UsageSnapshot};
        ProviderId::all()
            .iter()
            .take(n)
            .map(|id| {
                let headline = RateWindow::informational("$1.00").hidden_on_card();
                let result = ProviderFetchResult::new(UsageSnapshot::new(headline), "web");
                crate::live::to_provider(*id, Ok(result), None, chrono::Utc::now())
            })
            .collect()
    }

    fn view_with(cx: &mut TestAppContext, providers: usize) -> Entity<FloatBar> {
        cx.update(|app| crate::install_store(synthetic_providers(providers), None, None, app));
        cx.new(FloatBar::for_test)
    }

    #[test]
    fn a_burst_of_changes_reloads_twice_at_most() {
        let _guard = crate::view_tests::save_lock();
        let mut cx = crate::view_tests::test_cx();
        let _restore = save_cost_bar();
        let view = view_with(&mut cx, 3);
        view.update(&mut cx, |this, cx| {
            for _ in 0..10 {
                this.reload(cx);
            }
        });
        cx.run_until_parked();
        let (settings, usage) =
            view.read_with(&cx, |this, _| (this.settings_loads, this.usage_loads));
        assert_eq!(settings, 2, "settings loads for a burst of ten reloads");
        assert!(
            usage <= 2,
            "usage scans for a burst of ten reloads: {usage}"
        );
    }

    #[test]
    fn the_last_save_wins_and_later_changes_still_load() {
        let _guard = crate::view_tests::save_lock();
        let mut cx = crate::view_tests::test_cx();
        let _restore = save_cost_bar();
        let view = view_with(&mut cx, 3);
        view.update(&mut cx, |this, cx| {
            save_scale(100);
            this.reload(cx);
            save_scale(150);
            this.reload(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            view.read_with(&cx, |this, _| this.settings.float_bar_scale),
            150
        );
        view.update(&mut cx, |this, cx| {
            save_scale(125);
            this.reload(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            view.read_with(&cx, |this, _| this.settings.float_bar_scale),
            125
        );
    }

    fn synthetic_usage() -> HashMap<String, ProviderLocalUsageSummary> {
        let summary = serde_json::from_value(serde_json::json!({
            "todayCost": 1.5,
            "periodCost": 3.0,
            "reportingPeriod": "month",
            "estimateNote": "",
            "tokenCostUpdatedAtMs": 0
        }))
        .expect("summary");
        HashMap::from([("codex".to_string(), summary)])
    }

    #[test]
    fn a_finished_scan_shows_only_while_cost_is_on() {
        let _guard = crate::view_tests::save_lock();
        let mut cx = crate::view_tests::test_cx();
        let _restore = save_cost_bar();
        let view = view_with(&mut cx, 3);
        for (show, track) in [(true, true), (false, true), (true, false)] {
            view.update(&mut cx, |this, cx| {
                this.usage_loading = true;
                this.settings.float_bar_show_cost = show;
                this.settings.cost_usage_enabled = track;
                this.finish_local_usage(synthetic_usage(), cx);
                assert_eq!(
                    !this.local_usage.is_empty(),
                    show && track,
                    "show cost {show}, track costs {track}"
                );
            });
        }
    }

    #[test]
    fn turning_track_costs_off_clears_the_amounts_during_a_scan() {
        let _guard = crate::view_tests::save_lock();
        let mut cx = crate::view_tests::test_cx();
        let _restore = save_cost_bar();
        let view = view_with(&mut cx, 3);
        view.update(&mut cx, |this, cx| {
            this.settings.cost_usage_enabled = true;
            this.local_usage = synthetic_usage();
            this.usage_loading = true;
            // The saved settings have Track costs off.
            this.reload(cx);
        });
        cx.run_until_parked();
        view.read_with(&cx, |this, _| {
            assert!(this.usage_loading, "the scan is still running");
            assert!(this.local_usage.is_empty());
        });
    }

    #[test]
    fn a_change_during_a_scan_runs_one_more_scan_after_it() {
        let _guard = crate::view_tests::save_lock();
        let mut cx = crate::view_tests::test_cx();
        let _restore = save_cost_bar();
        let view = view_with(&mut cx, 3);
        view.update(&mut cx, |this, cx| {
            for _ in 0..3 {
                this.load_local_usage(cx);
            }
            assert_eq!(this.usage_loads, 1);
        });
        cx.run_until_parked();
        view.read_with(&cx, |this, _| {
            assert_eq!(this.usage_loads, 2);
            assert!(!this.usage_loading);
            assert!(!this.usage_changed_again);
        });
    }

    #[test]
    fn a_running_usage_scan_does_not_hold_back_a_settings_change() {
        let _guard = crate::view_tests::save_lock();
        let mut cx = crate::view_tests::test_cx();
        let _restore = save_cost_bar();
        let view = view_with(&mut cx, 3);
        view.update(&mut cx, |this, cx| {
            this.usage_loading = true;
            save_scale(150);
            this.reload(cx);
        });
        cx.run_until_parked();
        let (scale, loads, again) = view.read_with(&cx, |this, _| {
            (
                this.settings.float_bar_scale,
                this.usage_loads,
                this.usage_changed_again,
            )
        });
        assert_eq!(scale, 150, "the settings change is applied during a scan");
        assert_eq!(loads, 0, "no new usage scan starts during a running one");
        assert!(again, "the change waits for the running scan");
    }
}
