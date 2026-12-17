//! Menu pane: port of apps/desktop-tauri/src/surfaces/settings/tabs/MenuTab.tsx,
//! plus the float bar section from apps/desktop-tauri/src/floatbar/SettingsSection.tsx.
//!
//! Ported: every select and toggle in both files, each wired to Settings through
//! SettingsView::update. The Agent sessions SSH host list is an inline text input:
//! Enter saves, Escape discards, Backspace, typed text and paste edit it.
//! The tray panel scale, float bar opacity and float bar size use -/+ steppers
//! (step 5, clamped to the Tauri ranges) instead of drag sliders.
//! Not ported: the drag sliders (no slider helper exists in settings_window.rs);
//! the custom day count for the history window (preset choices only); and the
//! reset tray panel position action, which is shown disabled with its label
//! because there is no GPUI backend for reset_flyout_position.

use codexbar::cost_reporting_period::CostReportingPeriod;
use codexbar::settings::{CostSummaryDisplayStyle, WorkdayTickStyle};

use super::*;

/// Step size of the -/+ steppers, in the same units as the Settings value.
const STEP: u16 = 5;
const TRAY_SCALE_RANGE: (u16, u16) = (100, 200);
const FLOAT_OPACITY_RANGE: (u16, u16) = (30, 100);
const FLOAT_SCALE_RANGE: (u16, u16) = (75, 200);
/// Placeholder shown in the SSH host input when it is empty (literal in Tauri too).
const SSH_PLACEHOLDER: &str = "user@host, user@host";

/// Per-window state for this pane.
pub(crate) struct MenuState {
    /// Focus target for the SSH host input.
    ssh_focus: FocusHandle,
    /// Text being typed in the SSH host input; None when not editing.
    ssh_draft: Option<String>,
}

impl MenuState {
    pub(crate) fn new(cx: &mut Context<SettingsView>) -> Self {
        Self {
            ssh_focus: cx.focus_handle(),
            ssh_draft: None,
        }
    }
}

impl SettingsView {
    /// Nothing loads in the background: every value comes from Settings.
    pub(crate) fn menu_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn menu_pane(&self, cx: &mut Context<Self>) -> Div {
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
            s.quota_warning_markers_visible,
            |this, v, cx| this.update(cx, |st| st.quota_warning_markers_visible = v),
            cx,
        );
        let pace = self.toggle(
            "menu-show-pace",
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
        let tick = disabled_if(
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
            ),
            s.weekly_progress_work_days.is_none(),
        );
        let resets = self.select(
            "menu-reset-times",
            vec![
                ("countdown".to_string(), t(K::ResetTimesCountdown)),
                ("clock".to_string(), t(K::ResetTimesClockTime)),
            ],
            if s.reset_time_relative {
                "countdown"
            } else {
                "clock"
            },
            |this, v, cx| this.update(cx, |st| st.reset_time_relative = v == "countdown"),
            cx,
        );

        // Windows
        let always_top = self.toggle(
            "menu-panel-top",
            s.tray_panel_always_on_top,
            |this, v, cx| this.update(cx, |st| st.tray_panel_always_on_top = v),
            cx,
        );
        let movable = self.toggle(
            "menu-panel-movable",
            s.tray_panel_movable,
            |this, v, cx| this.update(cx, |st| st.tray_panel_movable = v),
            cx,
        );
        let reset_button = disabled_if(
            SettingsView::button(
                "menu-reset-panel",
                t(K::TrayPanelResetPositionButton),
                false,
            )
            .into_any_element(),
            true,
        );
        let exhausted = self.toggle(
            "menu-reset-exhausted",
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
        let scale = menu_stepper(
            ("menu-scale-down", "menu-scale-up"),
            s.tray_scale_percent,
            TRAY_SCALE_RANGE,
            |st, v| st.tray_scale_percent = v,
            false,
            cx,
        );

        // Content
        let highlight = self.toggle(
            "menu-highlight-hover",
            s.highlight_menu_cards_on_hover,
            |this, v, cx| this.update(cx, |st| st.highlight_menu_cards_on_hover = v),
            cx,
        );
        let layout = self.select(
            "menu-overview-layout",
            vec![
                ("detailed".to_string(), t(K::OverviewLayoutDetailed)),
                ("compact".to_string(), t(K::OverviewLayoutCompact)),
            ],
            &s.overview_layout,
            |this, v, cx| this.update(cx, |st| st.overview_layout = v.to_string()),
            cx,
        );
        let token_accounts = self.toggle(
            "menu-token-accounts",
            s.show_all_token_accounts_in_menu,
            |this, v, cx| this.update(cx, |st| st.show_all_token_accounts_in_menu = v),
            cx,
        );

        // Agent sessions
        let stay_awake = self.toggle(
            "menu-stay-awake",
            s.stay_awake_enabled,
            |this, v, cx| this.update(cx, |st| st.stay_awake_enabled = v),
            cx,
        );
        let sessions = self.toggle(
            "menu-sessions",
            s.agent_sessions_enabled,
            |this, v, cx| this.update(cx, |st| st.agent_sessions_enabled = v),
            cx,
        );
        let local_only = disabled_if(
            self.toggle(
                "menu-local-only",
                s.agent_sessions_local_only,
                |this, v, cx| this.update(cx, |st| st.agent_sessions_local_only = v),
                cx,
            ),
            local_off,
        );
        let ssh = ssh_hosts_input(self, ssh_off, cx);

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
        let period_options: Vec<(String, SharedString)> =
            cost_period_values(s.cost_reporting_period)
                .into_iter()
                .map(|p| (p.raw(), cost_period_label(lang, p)))
                .collect();
        let period_value = s.cost_reporting_period.raw();
        let period = self.select(
            "menu-cost-period",
            period_options,
            &period_value,
            |this, v, cx| {
                if let Some(p) = CostReportingPeriod::parse(v) {
                    this.update(cx, |st| st.cost_reporting_period = p);
                }
            },
            cx,
        );

        // Float bar
        let float_enabled = self.toggle(
            "menu-float-enabled",
            s.float_bar_enabled,
            |this, v, cx| this.update(cx, |st| st.float_bar_enabled = v),
            cx,
        );
        let orientation = disabled_if(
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
            ),
            float_off,
        );
        let style = disabled_if(
            self.select(
                "menu-float-style",
                vec![
                    ("floating".to_string(), t(K::FloatBarStyleFloating)),
                    ("taskbar".to_string(), t(K::FloatBarStyleTaskbar)),
                ],
                &s.float_bar_style,
                |this, v, cx| this.update(cx, |st| st.float_bar_style = v.to_string()),
                cx,
            ),
            float_off,
        );
        let opacity = menu_stepper(
            ("menu-float-opacity-down", "menu-float-opacity-up"),
            u16::from(s.float_bar_opacity),
            FLOAT_OPACITY_RANGE,
            |st, v| st.float_bar_opacity = v as u8,
            float_off,
            cx,
        );
        let size = menu_stepper(
            ("menu-float-size-down", "menu-float-size-up"),
            u16::from(s.float_bar_scale),
            FLOAT_SCALE_RANGE,
            |st, v| st.float_bar_scale = v as u8,
            float_off,
            cx,
        );
        let show_cost = disabled_if(
            self.toggle(
                "menu-float-cost",
                s.float_bar_show_cost,
                |this, v, cx| this.update(cx, |st| st.float_bar_show_cost = v),
                cx,
            ),
            float_off,
        );
        let show_reset = disabled_if(
            self.toggle(
                "menu-float-reset-inline",
                s.float_bar_show_reset_inline,
                |this, v, cx| this.update(cx, |st| st.float_bar_show_reset_inline = v),
                cx,
            ),
            float_off,
        );
        let show_weekly = disabled_if(
            self.toggle(
                "menu-float-weekly",
                s.float_bar_show_weekly,
                |this, v, cx| this.update(cx, |st| st.float_bar_show_weekly = v),
                cx,
            ),
            float_off,
        );
        let provider_order = disabled_if(
            self.toggle(
                "menu-float-provider-order",
                s.float_bar_use_provider_order,
                |this, v, cx| this.update(cx, |st| st.float_bar_use_provider_order = v),
                cx,
            ),
            float_off,
        );
        let invert = disabled_if(
            self.toggle(
                "menu-float-invert",
                s.float_bar_dark_text,
                |this, v, cx| this.update(cx, |st| st.float_bar_dark_text = v),
                cx,
            ),
            float_off,
        );
        let click_through = disabled_if(
            self.toggle(
                "menu-float-click-through",
                s.float_bar_click_through,
                |this, v, cx| this.update(cx, |st| st.float_bar_click_through = v),
                cx,
            ),
            float_off,
        );

        let groups = vec![
            Self::group(
                Some(t(K::MenuUsageSectionTitle)),
                vec![
                    Self::field(t(K::UsageBarsFillLabel), None, fill),
                    Self::field(
                        t(K::QuotaWarningMarkersLabel),
                        Some(t(K::QuotaWarningMarkersHelper)),
                        quota,
                    ),
                    Self::field(t(K::ShowPace), Some(t(K::ShowPaceHelper)), pace),
                    Self::field(t(K::WorkDaysLabel), None, work_days),
                    Self::field(
                        t(K::WorkdayTickAppearanceLabel),
                        Some(t(K::WorkdayTickAppearanceHelper)),
                        tick,
                    ),
                    Self::field(t(K::ResetTimesLabel), None, resets),
                ],
                None,
            ),
            Self::group(
                Some(t(K::MenuWindowsSectionTitle)),
                vec![
                    Self::field(
                        t(K::TrayPanelAlwaysOnTopLabel),
                        Some(t(K::TrayPanelAlwaysOnTopHelper)),
                        always_top,
                    ),
                    Self::field(
                        t(K::TrayPanelMovableLabel),
                        Some(t(K::TrayPanelMovableHelper)),
                        movable,
                    ),
                    reset_button,
                    Self::field(
                        t(K::ShowResetWhenExhausted),
                        Some(t(K::ShowResetWhenExhaustedHelper)),
                        exhausted,
                    ),
                    Self::field(
                        t(K::PanelStyleLabel),
                        Some(t(K::PanelStyleHelper)),
                        panel_style,
                    ),
                    Self::field(t(K::PanelScaleLabel), Some(t(K::PanelScaleHelper)), scale),
                ],
                None,
            ),
            Self::group(
                Some(t(K::MenuContentSectionTitle)),
                vec![
                    Self::field(t(K::HighlightMenuCardsOnHoverLabel), None, highlight),
                    Self::field(
                        t(K::OverviewLayoutLabel),
                        Some(t(K::OverviewLayoutHelper)),
                        layout,
                    ),
                    Self::field(
                        t(K::ShowAllTokenAccountsLabel),
                        Some(t(K::ShowAllTokenAccountsHelper)),
                        token_accounts,
                    ),
                ],
                None,
            ),
            Self::group(
                Some(t(K::AgentSessionsTitle)),
                vec![
                    Self::field(
                        t(K::AgentSessionsStayAwakeLabel),
                        Some(t(K::AgentSessionsStayAwakeHelper)),
                        stay_awake,
                    ),
                    Self::field(
                        t(K::AgentSessionsEnableLabel),
                        Some(t(K::AgentSessionsEnableHelper)),
                        sessions,
                    ),
                    Self::field(
                        t(K::AgentSessionsLocalOnlyLabel),
                        Some(t(K::AgentSessionsLocalOnlyHelper)),
                        local_only,
                    ),
                    Self::field(
                        t(K::AgentSessionsSshHostsLabel),
                        Some(t(K::AgentSessionsSshHostsHelper)),
                        ssh,
                    ),
                ],
                None,
            ),
            Self::group(
                Some(t(K::MenuCostSummarySectionTitle)),
                vec![
                    Self::field(
                        t(K::CostSummaryDisplayStyle),
                        Some(t(K::CostSummaryDisplayStyleHelper)),
                        summary,
                    ),
                    Self::field(
                        t(K::CostPeriodHistoryWindow),
                        Some(t(K::CostPeriodHistoryWindowHelper)),
                        period,
                    ),
                ],
                None,
            ),
            Self::group(
                Some(t(K::FloatBarSectionTitle)),
                vec![
                    Self::field(
                        t(K::FloatBarShowFloatingBar),
                        Some(t(K::FloatBarShowFloatingBarHelper)),
                        float_enabled,
                    ),
                    Self::field(
                        t(K::FloatBarOrientation),
                        Some(t(K::FloatBarOrientationHelper)),
                        orientation,
                    ),
                    Self::field(t(K::FloatBarStyle), Some(t(K::FloatBarStyleHelper)), style),
                    Self::field(
                        t(K::FloatBarOpacity),
                        Some(t(K::FloatBarOpacityHelper)),
                        opacity,
                    ),
                    Self::field(t(K::FloatBarSize), Some(t(K::FloatBarSizeHelper)), size),
                    Self::field(
                        t(K::FloatBarShowCost),
                        Some(t(K::FloatBarShowCostDescription)),
                        show_cost,
                    ),
                    Self::field(
                        t(K::FloatBarShowResetInline),
                        Some(t(K::FloatBarShowResetInlineHelper)),
                        show_reset,
                    ),
                    Self::field(
                        t(K::FloatBarShowWeekly),
                        Some(t(K::FloatBarShowWeeklyHelper)),
                        show_weekly,
                    ),
                    Self::field(
                        t(K::FloatBarUseProviderOrder),
                        Some(t(K::FloatBarUseProviderOrderHelper)),
                        provider_order,
                    ),
                    Self::field(
                        t(K::FloatBarInvertColors),
                        Some(t(K::FloatBarInvertColorsHelper)),
                        invert,
                    ),
                    Self::field(
                        t(K::FloatBarClickThrough),
                        Some(t(K::FloatBarClickThroughHelper)),
                        click_through,
                    ),
                ],
                None,
            ),
        ];

        div().flex().flex_col().gap(px(16.)).children(groups)
    }
}

/// SSH host list input. Click to edit, Enter saves, Escape discards.
fn ssh_hosts_input(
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
        (SSH_PLACEHOLDER.to_string(), TEXT_2)
    } else {
        (text, TEXT)
    };
    let border = if editing { ACCENT } else { MENU_BG };
    let input = div()
        .id("menu-ssh-hosts")
        .track_focus(&this.menu.ssh_focus)
        .min_w(px(220.))
        .h(px(28.))
        .px(px(11.))
        .flex()
        .items_center()
        .rounded(px(5.))
        .bg(rgb(MENU_BG))
        .border_1()
        .border_color(rgb(border))
        .text_color(rgb(color))
        .child(SharedString::from(shown))
        .on_click(cx.listener(|this, _, window, cx| {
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
                    if !command {
                        if let Some(typed) = ev.keystroke.key_char.clone() {
                            push_draft(this, &typed);
                        }
                    }
                }
            }
            cx.stop_propagation();
            cx.notify();
        }));
    disabled_if(input.into_any_element(), disabled)
}

/// Appends text to the SSH draft, starting from the saved hosts if not yet editing.
fn push_draft(this: &mut SettingsView, text: &str) {
    let base = this.settings.agent_session_ssh_hosts.join(", ");
    this.menu.ssh_draft.get_or_insert(base).push_str(text);
}

/// -/+ stepper for a numeric setting. Ids are (down, up).
fn menu_stepper(
    ids: (&'static str, &'static str),
    value: u16,
    range: (u16, u16),
    set: fn(&mut Settings, u16),
    disabled: bool,
    cx: &mut Context<SettingsView>,
) -> AnyElement {
    let down = step_value(value, false, range.0, range.1);
    let up = step_value(value, true, range.0, range.1);
    let row =
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(SettingsView::button(ids.0, "-".into(), false).on_click(
                cx.listener(move |this, _, _, cx| this.update(cx, move |st| set(st, down))),
            ))
            .child(
                div()
                    .min_w(px(44.))
                    .text_color(rgb(TEXT))
                    .child(format!("{value}%")),
            )
            .child(SettingsView::button(ids.1, "+".into(), false).on_click(
                cx.listener(move |this, _, _, cx| this.update(cx, move |st| set(st, up))),
            ));
    disabled_if(row.into_any_element(), disabled)
}

/// Moves a stepper value by STEP and clamps it to the range.
fn step_value(value: u16, up: bool, lo: u16, hi: u16) -> u16 {
    let next = if up {
        value.saturating_add(STEP)
    } else {
        value.saturating_sub(STEP)
    };
    next.clamp(lo, hi)
}

/// Local copy of the notifications pane helper: dims and blocks a control.
fn disabled_if(control: AnyElement, disabled: bool) -> AnyElement {
    if !disabled {
        return control;
    }
    div()
        .relative()
        .flex_none()
        .opacity(0.45)
        .child(control)
        .child(div().absolute().top_0().left_0().size_full().occlude())
        .into_any_element()
}

/// Splits the SSH host text on commas and newlines; trims and drops empties.
fn parse_ssh_hosts(raw: &str) -> Vec<String> {
    raw.split(|c| c == ',' || c == '\n')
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
    fn stepper_moves_by_five_and_stops_at_bounds() {
        assert_eq!(step_value(100, false, 100, 200), 100);
        assert_eq!(step_value(100, true, 100, 200), 105);
        assert_eq!(step_value(195, true, 100, 200), 200);
        assert_eq!(step_value(103, false, 100, 200), 100);
        assert_eq!(step_value(30, false, 30, 100), 30);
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
