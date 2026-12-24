//! Menu pane: port of apps/desktop-tauri/src/surfaces/settings/tabs/MenuTab.tsx,
//! plus the float bar section from apps/desktop-tauri/src/floatbar/SettingsSection.tsx.
//!
//! Ported: every select and toggle in both files, each wired to Settings through
//! SettingsView::update. The Agent sessions SSH host list is an inline text input:
//! Enter saves, Escape discards, Backspace, typed text and paste edit it.
//! The tray panel scale, float bar opacity and float bar size are drag sliders
//! (step 5, clamped to the Tauri ranges). The history window's period select has
//! a Custom option; a 1-365 day input appears under it.
//! Ported: "Put it back next to the tray" clears the saved tray panel position
//! (crate::reset_flyout_position) and reopens the flyout at the tray. It is enabled
//! only while the panel is movable and a position is saved.

use codexbar::cost_reporting_period::CostReportingPeriod;
use codexbar::settings::{CostSummaryDisplayStyle, WorkdayTickStyle};
use gpui::{MouseDownEvent, canvas};
use std::cell::Cell;
use std::rc::Rc;

use super::*;

/// Slider snap step, in the same units as the Settings value.
const STEP: u16 = 5;
/// Width of a drag slider track, in logical pixels.
const SLIDER_WIDTH: f32 = 180.0;
/// Period select value for the custom day count input.
const CUSTOM_PERIOD: &str = "custom";
const TRAY_SCALE_RANGE: (u16, u16) = (100, 200);
const FLOAT_OPACITY_RANGE: (u16, u16) = (30, 100);
const FLOAT_SCALE_RANGE: (u16, u16) = (75, 200);
/// Placeholder shown in the SSH host input when it is empty (literal in Tauri too).
const SSH_PLACEHOLDER: &str = "user@host, user@host";

/// A slider track's (origin x, width) in window pixels, set at paint.
type TrackBounds = Rc<Cell<Option<(f32, f32)>>>;

/// Per-window state for this pane.
pub(crate) struct MenuState {
    /// Focus target for the SSH host input.
    pub(super) ssh_focus: FocusHandle,
    /// Text being typed in the SSH host input; None when not editing.
    ssh_draft: Option<String>,
    /// Slider being dragged and its live value; None when no drag is on.
    slider_drag: Option<(SliderKind, u16)>,
    /// Track (origin x, width) in window pixels, measured at paint for each slider.
    slider_bounds: [TrackBounds; 3],
    /// True while the period select is on the custom day count.
    custom_open: bool,
    /// Text typed in the custom day count input; None when closed.
    custom_draft: Option<String>,
    /// Focus targets for the three sliders, so Tab reaches each one.
    slider_focus: [FocusHandle; 3],
    /// Focus target for the custom day count input.
    pub(super) custom_focus: FocusHandle,
}

impl MenuState {
    pub(crate) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self {
            ssh_focus: cx.focus_handle(),
            ssh_draft: None,
            slider_drag: None,
            slider_bounds: std::array::from_fn(|_| Rc::new(Cell::new(None))),
            custom_open: false,
            custom_draft: None,
            custom_focus: cx.focus_handle(),
            slider_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
        }
    }
}

impl SettingsView {
    /// Nothing loads in the background: every value comes from Settings.
    pub(crate) fn menu_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn menu_pane(&self, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let s = &self.settings;
        let lang = self.lang();
        let t = |k: K| -> SharedString { get_text(lang, k).into() };
        let float_off = !s.float_bar_enabled;
        let local_off = !s.agent_sessions_enabled;
        let ssh_off = !s.agent_sessions_enabled || s.agent_sessions_local_only;

        // Usage
        let fill = self.select(
            "menu-bars-fill",
            vec![
                ("used".to_string(), t(K::UsageBarsFillUsed)),
                ("remaining".to_string(), t(K::UsageBarsFillRemaining)),
            ],
            if s.show_as_used { "used" } else { "remaining" },
            |this, v, cx| this.update(cx, |st| st.show_as_used = v == "used"),
            cx,
        );
        let quota = self.toggle(
            "menu-quota-markers",
            t(K::QuotaWarningMarkersLabel),
            s.quota_warning_markers_visible,
            |this, v, cx| this.update(cx, |st| st.quota_warning_markers_visible = v),
            cx,
        );
        let pace = self.toggle(
            "menu-show-pace",
            t(K::ShowPace),
            s.show_pace,
            |this, v, cx| this.update(cx, |st| st.show_pace = v),
            cx,
        );
        let work_value = s
            .weekly_progress_work_days
            .map(|d| d.to_string())
            .unwrap_or_default();
        let work_options: Vec<(String, SharedString)> =
            std::iter::once((String::new(), t(K::Automatic)))
                .chain(
                    work_day_values(s.weekly_progress_work_days)
                        .into_iter()
                        .map(|d| (d.to_string(), work_day_label(lang, d))),
                )
                .collect();
        let work_days = self.select(
            "menu-work-days",
            work_options,
            &work_value,
            |this, v, cx| this.update(cx, |st| st.weekly_progress_work_days = parse_work_days(v)),
            cx,
        );
        let tick = disabled_if(s.weekly_progress_work_days.is_none(), || {
            self.select(
                "menu-workday-tick",
                vec![
                    (
                        WorkdayTickStyle::Hidden.as_str().to_string(),
                        t(K::WorkdayTickHidden),
                    ),
                    (
                        WorkdayTickStyle::Subtle.as_str().to_string(),
                        t(K::WorkdayTickSubtle),
                    ),
                    (
                        WorkdayTickStyle::HighContrast.as_str().to_string(),
                        t(K::WorkdayTickHighContrast),
                    ),
                ],
                s.workday_tick_style.as_str(),
                |this, v, cx| {
                    if let Some(style) = WorkdayTickStyle::parse(v) {
                        this.update(cx, |st| st.workday_tick_style = style);
                    }
                },
                cx,
            )
        });
        let resets = self.select(
            "menu-reset-times",
            vec![
                ("countdown".to_string(), t(K::ResetTimesCountdown)),
                ("clock".to_string(), t(K::ResetTimesClockTime)),
                (
                    "both".to_string(),
                    SharedString::from(format!(
                        "{} + {}",
                        t(K::ResetTimesCountdown),
                        t(K::ResetTimesClockTime)
                    )),
                ),
            ],
            if s.reset_time_show_both {
                "both"
            } else if s.reset_time_relative {
                "countdown"
            } else {
                "clock"
            },
            |this, v, cx| {
                this.update(cx, |st| {
                    if v == "both" {
                        st.reset_time_show_both = true;
                    } else {
                        st.reset_time_relative = v == "countdown";
                        st.reset_time_show_both = false;
                    }
                })
            },
            cx,
        );

        // Windows
        let always_top = self.toggle(
            "menu-panel-top",
            t(K::TrayPanelAlwaysOnTopLabel),
            s.tray_panel_always_on_top,
            |this, v, cx| this.update(cx, |st| st.tray_panel_always_on_top = v),
            cx,
        );
        let movable = self.toggle(
            "menu-panel-movable",
            t(K::TrayPanelMovableLabel),
            s.tray_panel_movable,
            |this, v, cx| this.update(cx, |st| st.tray_panel_movable = v),
            cx,
        );
        let placed = s.tray_panel_movable && crate::flyout_placement::stored().is_some();
        let reset_button = disabled_if(!placed, || {
            SettingsView::button_in(
                pal,
                "menu-reset-panel",
                t(K::TrayPanelResetPositionButton),
                false,
            )
            .on_press(cx.listener(|_this, _, _window, cx| {
                crate::reset_flyout_position(cx);
                cx.notify();
            }))
            .into_any_element()
        });
        let keep_height = self.toggle(
            "menu-panel-keep-height",
            t(K::TrayPanelKeepHeightLabel),
            s.tray_panel_keep_height,
            |this, v, cx| this.update(cx, |st| st.tray_panel_keep_height = v),
            cx,
        );
        let exhausted = self.toggle(
            "menu-reset-exhausted",
            t(K::ShowResetWhenExhausted),
            s.show_reset_when_exhausted,
            |this, v, cx| this.update(cx, |st| st.show_reset_when_exhausted = v),
            cx,
        );
        let panel_style = self.select(
            "menu-panel-style",
            vec![
                ("classic".to_string(), t(K::PanelStyleClassic)),
                ("modern".to_string(), t(K::PanelStyleModern)),
            ],
            &s.tray_panel_style,
            |this, v, cx| this.update(cx, |st| st.tray_panel_style = v.to_string()),
            cx,
        );
        let scale = self.slider(SliderKind::TrayScale, false, cx);

        // Content
        let highlight = self.toggle(
            "menu-highlight-hover",
            t(K::HighlightMenuCardsOnHoverLabel),
            s.highlight_menu_cards_on_hover,
            |this, v, cx| this.update(cx, |st| st.highlight_menu_cards_on_hover = v),
            cx,
        );
        let layout = self.select(
            "menu-overview-layout",
            vec![
                ("detailed".to_string(), t(K::OverviewLayoutDetailed)),
                ("compact".to_string(), t(K::OverviewLayoutCompact)),
                ("minimal".to_string(), t(K::OverviewLayoutMinimal)),
            ],
            &s.overview_layout,
            |this, v, cx| this.update(cx, |st| st.overview_layout = v.to_string()),
            cx,
        );
        let token_accounts = self.toggle(
            "menu-token-accounts",
            t(K::ShowAllTokenAccountsLabel),
            s.show_all_token_accounts_in_menu,
            |this, v, cx| this.update(cx, |st| st.show_all_token_accounts_in_menu = v),
            cx,
        );

        // Agent sessions
        let stay_awake = self.toggle(
            "menu-stay-awake",
            t(K::AgentSessionsStayAwakeLabel),
            s.stay_awake_enabled,
            |this, v, cx| this.update(cx, |st| st.stay_awake_enabled = v),
            cx,
        );
        let sessions = self.toggle(
            "menu-sessions",
            t(K::AgentSessionsEnableLabel),
            s.agent_sessions_enabled,
            |this, v, cx| this.update(cx, |st| st.agent_sessions_enabled = v),
            cx,
        );
        let local_only = disabled_if(local_off, || {
            self.toggle(
                "menu-local-only",
                t(K::AgentSessionsLocalOnlyLabel),
                s.agent_sessions_local_only,
                |this, v, cx| this.update(cx, |st| st.agent_sessions_local_only = v),
                cx,
            )
        });
        let ssh = ssh_hosts_input(pal, self, ssh_off, cx);

        // Cost
        let summary = self.select(
            "menu-cost-summary",
            vec![
                ("compact".to_string(), t(K::CostSummaryStyleCompact)),
                ("detailed".to_string(), t(K::CostSummaryStyleDetailed)),
                ("hidden".to_string(), t(K::CostSummaryStyleHidden)),
            ],
            cost_summary_key(s.cost_summary_display_style),
            |this, v, cx| {
                if let Some(style) = cost_summary_from_key(v) {
                    this.update(cx, |st| st.cost_summary_display_style = style);
                }
            },
            cx,
        );
        let mut period_options: Vec<(String, SharedString)> =
            cost_period_values(s.cost_reporting_period)
                .into_iter()
                .map(|p| (p.raw(), cost_period_label(lang, p)))
                .collect();
        period_options.push((CUSTOM_PERIOD.to_string(), t(K::CostPeriodCustom)));
        let period_value = if self.menu.custom_open {
            CUSTOM_PERIOD.to_string()
        } else {
            s.cost_reporting_period.raw()
        };
        let period_select = self.select(
            "menu-cost-period",
            period_options,
            &period_value,
            |this, v, cx| {
                if v == CUSTOM_PERIOD {
                    let seed = match this.settings.cost_reporting_period {
                        CostReportingPeriod::Rolling(n) => n.to_string(),
                        _ => "30".to_string(),
                    };
                    this.menu.custom_open = true;
                    this.menu.custom_draft = Some(seed);
                    cx.notify();
                    return;
                }
                this.menu.custom_open = false;
                this.menu.custom_draft = None;
                if let Some(p) = CostReportingPeriod::parse(v) {
                    this.update(cx, |st| st.cost_reporting_period = p);
                }
            },
            cx,
        );
        let period = if self.menu.custom_open {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(period_select)
                .child(self.custom_days_row(cx))
                .into_any_element()
        } else {
            period_select
        };

        // Float bar
        let float_enabled = self.toggle(
            "menu-float-enabled",
            t(K::FloatBarShowFloatingBar),
            s.float_bar_enabled,
            |this, v, cx| this.update(cx, |st| st.float_bar_enabled = v),
            cx,
        );
        let orientation = disabled_if(float_off, || {
            self.select(
                "menu-float-orientation",
                vec![
                    (
                        "horizontal".to_string(),
                        t(K::FloatBarOrientationHorizontal),
                    ),
                    ("vertical".to_string(), t(K::FloatBarOrientationVertical)),
                ],
                &s.float_bar_orientation,
                |this, v, cx| this.update(cx, |st| st.float_bar_orientation = v.to_string()),
                cx,
            )
        });
        let style = disabled_if(float_off, || {
            self.select(
                "menu-float-style",
                vec![
                    ("floating".to_string(), t(K::FloatBarStyleFloating)),
                    ("taskbar".to_string(), t(K::FloatBarStyleTaskbar)),
                ],
                &s.float_bar_style,
                |this, v, cx| this.update(cx, |st| st.float_bar_style = v.to_string()),
                cx,
            )
        });
        let opacity = self.slider(SliderKind::FloatOpacity, float_off, cx);
        let size = self.slider(SliderKind::FloatSize, float_off, cx);
        let show_cost = disabled_if(float_off, || {
            self.toggle(
                "menu-float-cost",
                t(K::FloatBarShowCost),
                s.float_bar_show_cost,
                |this, v, cx| this.update(cx, |st| st.float_bar_show_cost = v),
                cx,
            )
        });
        let show_reset = disabled_if(float_off, || {
            self.toggle(
                "menu-float-reset-inline",
                t(K::FloatBarShowResetInline),
                s.float_bar_show_reset_inline,
                |this, v, cx| this.update(cx, |st| st.float_bar_show_reset_inline = v),
                cx,
            )
        });
        let show_weekly = disabled_if(float_off, || {
            self.toggle(
                "menu-float-weekly",
                t(K::FloatBarShowWeekly),
                s.float_bar_show_weekly,
                |this, v, cx| this.update(cx, |st| st.float_bar_show_weekly = v),
                cx,
            )
        });
        let provider_order = disabled_if(float_off, || {
            self.toggle(
                "menu-float-provider-order",
                t(K::FloatBarUseProviderOrder),
                s.float_bar_use_provider_order,
                |this, v, cx| this.update(cx, |st| st.float_bar_use_provider_order = v),
                cx,
            )
        });
        let invert = disabled_if(float_off, || {
            self.toggle(
                "menu-float-invert",
                t(K::FloatBarInvertColors),
                s.float_bar_dark_text,
                |this, v, cx| this.update(cx, |st| st.float_bar_dark_text = v),
                cx,
            )
        });
        let click_through = disabled_if(float_off, || {
            self.toggle(
                "menu-float-click-through",
                t(K::FloatBarClickThrough),
                s.float_bar_click_through,
                |this, v, cx| this.update(cx, |st| st.float_bar_click_through = v),
                cx,
            )
        });

        let groups = vec![
            Self::group_in(
                pal,
                Some(t(K::MenuUsageSectionTitle)),
                vec![
                    Self::field_in(pal, t(K::UsageBarsFillLabel), None, fill),
                    Self::field_in(
                        pal,
                        t(K::QuotaWarningMarkersLabel),
                        Some(t(K::QuotaWarningMarkersHelper)),
                        quota,
                    ),
                    Self::field_in(pal, t(K::ShowPace), Some(t(K::ShowPaceHelper)), pace),
                    Self::field_in(pal, t(K::WorkDaysLabel), None, work_days),
                    Self::field_in(
                        pal,
                        t(K::WorkdayTickAppearanceLabel),
                        Some(t(K::WorkdayTickAppearanceHelper)),
                        tick,
                    ),
                    Self::field_in(pal, t(K::ResetTimesLabel), None, resets),
                ],
                None,
            ),
            Self::group_in(
                pal,
                Some(t(K::MenuWindowsSectionTitle)),
                vec![
                    Self::field_in(
                        pal,
                        t(K::TrayPanelAlwaysOnTopLabel),
                        Some(t(K::TrayPanelAlwaysOnTopHelper)),
                        always_top,
                    ),
                    Self::field_in(
                        pal,
                        t(K::TrayPanelMovableLabel),
                        Some(t(K::TrayPanelMovableHelper)),
                        movable,
                    ),
                    reset_button,
                    Self::field_in(
                        pal,
                        t(K::TrayPanelKeepHeightLabel),
                        Some(t(K::TrayPanelKeepHeightHelper)),
                        keep_height,
                    ),
                    Self::field_in(
                        pal,
                        t(K::ShowResetWhenExhausted),
                        Some(t(K::ShowResetWhenExhaustedHelper)),
                        exhausted,
                    ),
                    Self::field_in(
                        pal,
                        t(K::PanelStyleLabel),
                        Some(t(K::PanelStyleHelper)),
                        panel_style,
                    ),
                    Self::field_in(
                        pal,
                        t(K::PanelScaleLabel),
                        Some(t(K::PanelScaleHelper)),
                        scale,
                    ),
                ],
                None,
            ),
            Self::group_in(
                pal,
                Some(t(K::MenuContentSectionTitle)),
                vec![
                    Self::field_in(pal, t(K::HighlightMenuCardsOnHoverLabel), None, highlight),
                    Self::field_in(
                        pal,
                        t(K::OverviewLayoutLabel),
                        Some(t(K::OverviewLayoutHelper)),
                        layout,
                    ),
                    Self::field_in(
                        pal,
                        t(K::ShowAllTokenAccountsLabel),
                        Some(t(K::ShowAllTokenAccountsHelper)),
                        token_accounts,
                    ),
                ],
                None,
            ),
            Self::group_in(
                pal,
                Some(t(K::AgentSessionsTitle)),
                vec![
                    Self::field_in(
                        pal,
                        t(K::AgentSessionsStayAwakeLabel),
                        Some(t(K::AgentSessionsStayAwakeHelper)),
                        stay_awake,
                    ),
                    Self::field_in(
                        pal,
                        t(K::AgentSessionsEnableLabel),
                        Some(t(K::AgentSessionsEnableHelper)),
                        sessions,
                    ),
                    Self::field_in(
                        pal,
                        t(K::AgentSessionsLocalOnlyLabel),
                        Some(t(K::AgentSessionsLocalOnlyHelper)),
                        local_only,
                    ),
                    Self::field_in(
                        pal,
                        t(K::AgentSessionsSshHostsLabel),
                        Some(t(K::AgentSessionsSshHostsHelper)),
                        ssh,
                    ),
                ],
                None,
            ),
            Self::group_in(
                pal,
                Some(t(K::MenuCostSummarySectionTitle)),
                vec![
                    Self::field_in(
                        pal,
                        t(K::CostSummaryDisplayStyle),
                        Some(t(K::CostSummaryDisplayStyleHelper)),
                        summary,
                    ),
                    Self::field_in(
                        pal,
                        t(K::CostPeriodHistoryWindow),
                        Some(t(K::CostPeriodHistoryWindowHelper)),
                        period,
                    ),
                ],
                None,
            ),
            Self::group_in(
                pal,
                Some(t(K::FloatBarSectionTitle)),
                vec![
                    Self::field_in(
                        pal,
                        t(K::FloatBarShowFloatingBar),
                        Some(t(K::FloatBarShowFloatingBarHelper)),
                        float_enabled,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarOrientation),
                        Some(t(K::FloatBarOrientationHelper)),
                        orientation,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarStyle),
                        Some(t(K::FloatBarStyleHelper)),
                        style,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarOpacity),
                        Some(t(K::FloatBarOpacityHelper)),
                        opacity,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarSize),
                        Some(t(K::FloatBarSizeHelper)),
                        size,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarShowCost),
                        Some(t(K::FloatBarShowCostDescription)),
                        show_cost,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarShowResetInline),
                        Some(t(K::FloatBarShowResetInlineHelper)),
                        show_reset,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarShowWeekly),
                        Some(t(K::FloatBarShowWeeklyHelper)),
                        show_weekly,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarUseProviderOrder),
                        Some(t(K::FloatBarUseProviderOrderHelper)),
                        provider_order,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarInvertColors),
                        Some(t(K::FloatBarInvertColorsHelper)),
                        invert,
                    ),
                    Self::field_in(
                        pal,
                        t(K::FloatBarClickThrough),
                        Some(t(K::FloatBarClickThroughHelper)),
                        click_through,
                    ),
                ],
                None,
            ),
        ];

        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .children(groups)
            .on_mouse_move(
                cx.listener(|this, ev: &MouseMoveEvent, _, cx| slider_move(this, ev, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| slider_end(this, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| slider_end(this, cx)),
            )
    }

    /// Drag slider with a value label. The drag value stays in MenuState until
    /// release; then one update() saves it, so Settings is written once per drag.
    fn slider(&self, kind: SliderKind, disabled: bool, cx: &mut Context<Self>) -> AnyElement {
        let pal = self.pal;
        let (lo, hi) = kind.range();
        let shown = match self.menu.slider_drag {
            Some((k, v)) if k == kind => v,
            _ => kind.get(&self.settings),
        };
        let frac = if hi > lo {
            f32::from(shown - lo) / f32::from(hi - lo)
        } else {
            0.0
        };
        let fill = SLIDER_WIDTH * frac;
        let measured = self.menu.slider_bounds[kind.index()].clone();
        let track = div()
            .id(("menu-slider", kind.index()))
            .track_focus(&self.menu.slider_focus[kind.index()])
            .focus_ring(pal.accent)
            .role(Role::Slider)
            .aria_label(self.t(kind.label_key()))
            .relative()
            .w(px(SLIDER_WIDTH))
            .h(px(20.))
            .child(
                canvas(
                    move |bounds, _, _| {
                        measured.set(Some((
                            f32::from(bounds.origin.x),
                            f32::from(bounds.size.width),
                        )));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .top(px(9.))
                    .left_0()
                    .w(px(SLIDER_WIDTH))
                    .h(px(2.))
                    .rounded_full()
                    .bg(rgb(pal.track)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(9.))
                    .left_0()
                    .w(px(fill))
                    .h(px(2.))
                    .rounded_full()
                    .bg(rgb(pal.accent)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(3.))
                    .left(px(fill - 7.))
                    .size(px(14.))
                    .rounded_full()
                    .bg(rgb(pal.ink)),
            )
            .when(!disabled, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        let Some((origin, width)) = this.menu.slider_bounds[kind.index()].get()
                        else {
                            return;
                        };
                        let v = slider_value_at(f32::from(ev.position.x), origin, width, lo, hi);
                        this.menu.slider_drag = Some((kind, v));
                        cx.notify();
                    }),
                )
            })
            .when(!disabled, |d| {
                d.on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                    let (lo, hi) = kind.range();
                    let current = kind.get(&this.settings);
                    let next = match ev.keystroke.key.as_str() {
                        "left" | "down" => current.saturating_sub(STEP).max(lo),
                        "right" | "up" => (current + STEP).min(hi),
                        "home" => lo,
                        "end" => hi,
                        _ => return,
                    };
                    if next != current {
                        this.update(cx, move |st| kind.set(st, next));
                    }
                }))
            });
        let label = div()
            .min_w(px(44.))
            .text_color(rgb(pal.text))
            .child(format!("{shown}%"));
        let row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(track)
            .child(label);
        disabled_if(disabled, || row.into_any_element())
    }

    /// Custom day count input for the history window, shown under the period select.
    fn custom_days_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = self.pal;
        let draft = self.menu.custom_draft.clone().unwrap_or_default();
        let invalid = !draft.is_empty() && parse_custom_days(&draft).is_none();
        let (border, color) = if invalid {
            (pal.error_row, pal.error_row)
        } else {
            (pal.track, pal.text)
        };
        let label: SharedString = get_text(self.lang(), K::CostPeriodCustomDays).into();
        let text = if draft.is_empty() {
            let placeholder = label.clone();
            div().text_color(rgb(pal.text_2)).child(placeholder)
        } else {
            div()
                .text_color(rgb(color))
                .child(SharedString::from(draft))
        };
        div()
            .id("menu-custom-days")
            .role(Role::TextInput)
            .aria_label(label)
            .track_focus(&self.menu.custom_focus)
            .w(px(180.))
            .h(px(28.))
            .px(px(11.))
            .flex()
            .items_center()
            .rounded(px(5.))
            .bg(rgb(pal.menu_bg))
            .border_1()
            .border_color(rgb(border))
            .on_press(cx.listener(|this, _, window, cx| {
                window.focus(&this.menu.custom_focus, cx);
                cx.notify();
            }))
            .on_key_down(
                cx.listener(|this, ev: &KeyDownEvent, _, cx| custom_days_key(this, ev, cx)),
            )
            .child(text)
            .into_any_element()
    }
}

/// Which menu slider a drag or value belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SliderKind {
    TrayScale,
    FloatOpacity,
    FloatSize,
}

impl SliderKind {
    fn label_key(self) -> K {
        match self {
            Self::TrayScale => K::PanelScaleLabel,
            Self::FloatOpacity => K::FloatBarOpacityAriaLabel,
            Self::FloatSize => K::FloatBarSizeAriaLabel,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::TrayScale => 0,
            Self::FloatOpacity => 1,
            Self::FloatSize => 2,
        }
    }

    fn range(self) -> (u16, u16) {
        match self {
            Self::TrayScale => TRAY_SCALE_RANGE,
            Self::FloatOpacity => FLOAT_OPACITY_RANGE,
            Self::FloatSize => FLOAT_SCALE_RANGE,
        }
    }

    fn get(self, s: &Settings) -> u16 {
        match self {
            Self::TrayScale => s.tray_scale_percent,
            Self::FloatOpacity => u16::from(s.float_bar_opacity),
            Self::FloatSize => u16::from(s.float_bar_scale),
        }
    }

    fn set(self, s: &mut Settings, v: u16) {
        match self {
            Self::TrayScale => s.tray_scale_percent = v,
            Self::FloatOpacity => s.float_bar_opacity = v as u8,
            Self::FloatSize => s.float_bar_scale = v as u8,
        }
    }
}

/// Rounds a raw slider position to the nearest STEP and clamps it to the range.
fn slider_snap(raw: f32, lo: u16, hi: u16) -> u16 {
    let stepped = (raw / f32::from(STEP)).round() as u16 * STEP;
    stepped.clamp(lo, hi)
}

/// Maps a pointer x position onto the track (origin and width in window pixels).
fn slider_value_at(x: f32, origin: f32, width: f32, lo: u16, hi: u16) -> u16 {
    let frac = if width > 0.0 {
        ((x - origin) / width).clamp(0.0, 1.0)
    } else {
        0.0
    };
    slider_snap(f32::from(lo) + frac * f32::from(hi - lo), lo, hi)
}

/// Mouse move while a slider is dragged: updates the live value, saves nothing.
fn slider_move(this: &mut SettingsView, ev: &MouseMoveEvent, cx: &mut Context<SettingsView>) {
    let Some((kind, current)) = this.menu.slider_drag else {
        return;
    };
    if ev.pressed_button != Some(MouseButton::Left) {
        return;
    }
    let Some((origin, width)) = this.menu.slider_bounds[kind.index()].get() else {
        return;
    };
    let (lo, hi) = kind.range();
    let v = slider_value_at(f32::from(ev.position.x), origin, width, lo, hi);
    if v != current {
        this.menu.slider_drag = Some((kind, v));
        cx.notify();
    }
}

/// Mouse release: saves the dragged value once, if it changed.
fn slider_end(this: &mut SettingsView, cx: &mut Context<SettingsView>) {
    let Some((kind, v)) = this.menu.slider_drag.take() else {
        return;
    };
    if kind.get(&this.settings) != v {
        this.update(cx, move |st| kind.set(st, v));
    } else {
        cx.notify();
    }
}

/// Parses the custom history day count: whole days from 1 to 365.
fn parse_custom_days(raw: &str) -> Option<CostReportingPeriod> {
    let n: u32 = raw.trim().parse().ok()?;
    (1..=365)
        .contains(&n)
        .then(|| CostReportingPeriod::rolling(n))
}

/// Keys for the custom day input: digits, Backspace, Enter saves, Escape closes.
fn custom_days_key(this: &mut SettingsView, ev: &KeyDownEvent, cx: &mut Context<SettingsView>) {
    let Some(mut draft) = this.menu.custom_draft.clone() else {
        return;
    };
    let mods = &ev.keystroke.modifiers;
    let command = mods.platform || mods.control;
    let mut close = false;
    match ev.keystroke.key.as_str() {
        "escape" => close = true,
        "enter" => {
            if let Some(p) = parse_custom_days(&draft) {
                this.update(cx, |st| st.cost_reporting_period = p);
                close = true;
            }
        }
        "backspace" => {
            draft.pop();
        }
        "v" if command => {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                for ch in text.chars().filter(|c| c.is_ascii_digit()) {
                    if draft.len() < 3 {
                        draft.push(ch);
                    }
                }
            }
        }
        _ => {
            if !command && let Some(text) = ev.keystroke.key_char.as_deref() {
                for ch in text.chars().filter(|c| c.is_ascii_digit()) {
                    if draft.len() < 3 {
                        draft.push(ch);
                    }
                }
            }
        }
    }
    if close {
        this.menu.custom_open = false;
        this.menu.custom_draft = None;
    } else {
        this.menu.custom_draft = Some(draft);
    }
    cx.notify();
}

/// SSH host list input. Click to edit, Enter saves, Escape discards.
fn ssh_hosts_input(
    pal: crate::theme::Palette,
    this: &SettingsView,
    disabled: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let editing = this.menu.ssh_draft.is_some();
    let text = this
        .menu
        .ssh_draft
        .clone()
        .unwrap_or_else(|| this.settings.agent_session_ssh_hosts.join(", "));
    let (shown, color) = if text.is_empty() {
        (SSH_PLACEHOLDER.to_string(), pal.text_2)
    } else {
        (text, pal.text)
    };
    let border = if editing { pal.accent } else { pal.menu_bg };
    let _covered = cover_if(disabled);
    let input = div()
        .id("menu-ssh-hosts")
        .role(Role::TextInput)
        .aria_label(get_text(this.lang(), K::AgentSessionsSshHostsLabel))
        .track_focus(&this.menu.ssh_focus)
        .min_w(px(220.))
        .h(px(28.))
        .px(px(11.))
        .flex()
        .items_center()
        .rounded(px(5.))
        .bg(rgb(pal.menu_bg))
        .border_1()
        .border_color(rgb(border))
        .text_color(rgb(color))
        .child(SharedString::from(shown))
        .on_press(cx.listener(|this, _, window, cx| {
            if this.menu.ssh_draft.is_none() {
                this.menu.ssh_draft = Some(this.settings.agent_session_ssh_hosts.join(", "));
            }
            window.focus(&this.menu.ssh_focus, cx);
            cx.notify();
        }))
        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
            let mods = &ev.keystroke.modifiers;
            let command = mods.platform || mods.control;
            match ev.keystroke.key.as_str() {
                "enter" => {
                    if let Some(draft) = this.menu.ssh_draft.take() {
                        let hosts = parse_ssh_hosts(&draft);
                        this.update(cx, |st| st.agent_session_ssh_hosts = hosts);
                    }
                }
                "escape" => this.menu.ssh_draft = None,
                "backspace" => {
                    if let Some(draft) = this.menu.ssh_draft.as_mut() {
                        draft.pop();
                    }
                }
                "v" if command => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        push_draft(this, &text.replace('\r', "").replace('\n', ", "));
                    }
                }
                _ => {
                    if !command && let Some(typed) = ev.keystroke.key_char.clone() {
                        push_draft(this, &typed);
                    }
                }
            }
            cx.stop_propagation();
            cx.notify();
        }));
    disabled_if(disabled, || input.into_any_element())
}

/// Appends text to the SSH draft, starting from the saved hosts if not yet editing.
fn push_draft(this: &mut SettingsView, text: &str) {
    let base = this.settings.agent_session_ssh_hosts.join(", ");
    this.menu.ssh_draft.get_or_insert(base).push_str(text);
}

/// Splits the SSH host text on commas and newlines; trims and drops empties.
fn parse_ssh_hosts(raw: &str) -> Vec<String> {
    raw.split([',', '\n'])
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .map(str::to_string)
        .collect()
}

/// Preset work-day counts, plus the current value when it is not a preset.
fn work_day_values(current: Option<u8>) -> Vec<u8> {
    let mut days = vec![4, 5, 6, 7];
    if let Some(day) = current.filter(|day| !days.contains(day)) {
        days.push(day);
        days.sort_unstable();
    }
    days
}

/// Empty text means Automatic (None); anything other than 1 to 7 is rejected.
fn parse_work_days(raw: &str) -> Option<u8> {
    raw.parse::<u8>().ok().filter(|day| (1..=7).contains(day))
}

fn work_day_label(lang: Language, day: u8) -> SharedString {
    let n = day.to_string();
    format_locale(lang, K::WorkDaysCount, &[n.as_str()]).into()
}

/// Preset history windows, plus the current value when it is not a preset.
fn cost_period_values(current: CostReportingPeriod) -> Vec<CostReportingPeriod> {
    let mut values = vec![
        CostReportingPeriod::Rolling(7),
        CostReportingPeriod::Rolling(30),
        CostReportingPeriod::Rolling(90),
        CostReportingPeriod::MonthToDate,
        CostReportingPeriod::AllAvailable,
    ];
    if !values.contains(&current) {
        values.insert(values.len() - 1, current);
    }
    values
}

fn cost_period_label(lang: Language, period: CostReportingPeriod) -> SharedString {
    match period {
        CostReportingPeriod::Rolling(days) => {
            let n = days.to_string();
            format_locale(lang, K::CostPeriodLastDays, &[n.as_str()]).into()
        }
        CostReportingPeriod::MonthToDate => get_text(lang, K::CostPeriodMonthToDate).into(),
        CostReportingPeriod::AllAvailable => get_text(lang, K::CostPeriodAll).into(),
    }
}

fn cost_summary_key(style: CostSummaryDisplayStyle) -> &'static str {
    match style {
        CostSummaryDisplayStyle::Compact => "compact",
        CostSummaryDisplayStyle::Detailed => "detailed",
        CostSummaryDisplayStyle::Hidden => "hidden",
    }
}

fn cost_summary_from_key(key: &str) -> Option<CostSummaryDisplayStyle> {
    match key {
        "compact" => Some(CostSummaryDisplayStyle::Compact),
        "detailed" => Some(CostSummaryDisplayStyle::Detailed),
        "hidden" => Some(CostSummaryDisplayStyle::Hidden),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_hosts_split_on_commas_and_newlines() {
        assert_eq!(
            parse_ssh_hosts(" a@x.example , b@y.example\n\n,c@z.example "),
            vec!["a@x.example", "b@y.example", "c@z.example"]
        );
        assert!(parse_ssh_hosts(" , \n").is_empty());
    }

    #[test]
    fn work_days_parse_accepts_one_to_seven_only() {
        assert_eq!(parse_work_days(""), None);
        assert_eq!(parse_work_days("0"), None);
        assert_eq!(parse_work_days("8"), None);
        assert_eq!(parse_work_days("x"), None);
        assert_eq!(parse_work_days("5"), Some(5));
    }

    #[test]
    fn work_day_values_keep_a_custom_current_value_once() {
        assert_eq!(work_day_values(Some(5)), vec![4, 5, 6, 7]);
        assert_eq!(work_day_values(Some(3)), vec![3, 4, 5, 6, 7]);
        assert_eq!(work_day_values(None), vec![4, 5, 6, 7]);
    }

    #[test]
    fn slider_values_snap_to_five_within_bounds() {
        assert_eq!(slider_snap(101.0, 100, 200), 100);
        assert_eq!(slider_snap(103.0, 100, 200), 105);
        assert_eq!(slider_snap(10.0, 30, 100), 30);
        assert_eq!(slider_snap(999.0, 75, 200), 200);
        assert_eq!(slider_value_at(150.0, 100.0, 200.0, 100, 200), 125);
        assert_eq!(slider_value_at(-50.0, 100.0, 200.0, 30, 100), 30);
    }

    #[test]
    fn custom_days_accept_one_to_365_only() {
        for bad in ["0", "", "abc", "366"] {
            assert!(parse_custom_days(bad).is_none(), "{bad}");
        }
        assert!(matches!(
            parse_custom_days("1"),
            Some(CostReportingPeriod::Rolling(1))
        ));
        assert!(matches!(
            parse_custom_days("365"),
            Some(CostReportingPeriod::Rolling(365))
        ));
    }

    #[test]
    fn cost_summary_keys_round_trip() {
        for style in [
            CostSummaryDisplayStyle::Compact,
            CostSummaryDisplayStyle::Detailed,
            CostSummaryDisplayStyle::Hidden,
        ] {
            assert_eq!(cost_summary_from_key(cost_summary_key(style)), Some(style));
        }
        assert_eq!(cost_summary_from_key("bogus"), None);
    }

    #[test]
    fn cost_period_values_include_presets_and_current() {
        let custom = cost_period_values(CostReportingPeriod::Rolling(14));
        assert!(custom.contains(&CostReportingPeriod::Rolling(14)));
        assert!(custom.contains(&CostReportingPeriod::MonthToDate));
        assert!(custom.contains(&CostReportingPeriod::AllAvailable));
        let preset = cost_period_values(CostReportingPeriod::Rolling(30));
        assert_eq!(
            preset
                .iter()
                .filter(|p| **p == CostReportingPeriod::Rolling(30))
                .count(),
            1
        );
    }
}
