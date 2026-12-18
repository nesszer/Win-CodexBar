//! Menu pane: usage, windows, content, agent sessions, cost summary and the float bar.
//! Ported from apps/desktop-gpui/src/settings_window/menu_pane.rs and the Tauri MenuTab.

use codexbar::cost_reporting_period::{
    CostReportingPeriod, DEFAULT_ROLLING_DAYS, MAX_ROLLING_DAYS,
};
use codexbar::locale::LocaleKey as K;
use codexbar::settings::{
    CostSummaryDisplayStyle, WEEKLY_PROGRESS_WORK_DAYS_MAX, WorkdayTickStyle,
};
use rune::edit::TextEdit;
use rune::tok::TextStyle;
use rune::{Cx, El, Tx, col, el, row, text};
use rune_kit::{Kit, TextInput};

use crate::settings::{SettingsWin, ui};

/// Step of the -/+ steppers that stand in for the GPUI sliders.
const STEP: u16 = 5;
/// Select id that opens the custom-days field.
const CUSTOM_PERIOD: &str = "custom";
/// Example shown in the SSH hosts box, as in the GPUI port.
const SSH_PLACEHOLDER: &str = "user@host, user@host";
/// Work-day choices offered next to Automatic.
const WORK_DAY_CHOICES: [u8; 4] = [4, 5, 6, 7];

/// This pane's own UI state (open popups, text being edited, scroll). Only this piece edits it.
#[derive(Default)]
pub struct State {
    /// Draft of the SSH hosts box; committed on Enter or blur.
    ssh_draft: Option<TextEdit>,
    /// Whether the custom cost-period days field is open.
    custom_open: bool,
    /// Draft of the custom days field; committed on Enter or blur when valid.
    custom_draft: Option<TextEdit>,
}

/// One settings row: its key, its label and helper text, and whether its control takes input.
struct Setting<'a> {
    key: &'a str,
    label: K,
    helper: Option<K>,
    enabled: bool,
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    let usage = usage_group(s, k, layer);
    let windows = windows_group(s, k, layer);
    let content = content_group(s, k, layer);
    let sessions = sessions_group(s, k);
    let cost = cost_group(s, k, layer);
    let float = float_group(s, k, layer);
    col()
        .key("menu-pane")
        .gap(16.0)
        .child(usage)
        .child(windows)
        .child(content)
        .child(sessions)
        .child(cost)
        .child(float)
}

fn usage_group(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.settings;
    let fill = if settings.show_as_used {
        "used"
    } else {
        "remaining"
    };
    let reset = if settings.reset_time_relative {
        "countdown"
    } else {
        "clock"
    };
    let work_days = settings.weekly_progress_work_days;
    let work_current = work_days.map_or_else(String::new, |days| days.to_string());
    let tick_enabled = work_days.is_some();
    let tick_current = tick_id(&settings.workday_tick_style);
    let fields = vec![
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "menu-bars-fill",
                label: K::UsageBarsFillLabel,
                helper: None,
                enabled: true,
            },
            &options(
                s,
                vec![
                    ("used", K::UsageBarsFillUsed),
                    ("remaining", K::UsageBarsFillRemaining),
                ],
            ),
            fill,
            |s: &mut SettingsWin, id: &str| {
                let used = id == "used";
                s.update(move |c| c.show_as_used = used);
            },
        ),
        toggle_row(
            s,
            Setting {
                key: "menu-quota-markers",
                label: K::QuotaWarningMarkersLabel,
                helper: Some(K::QuotaWarningMarkersHelper),
                enabled: true,
            },
            settings.quota_warning_markers_visible,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.quota_warning_markers_visible = on),
        ),
        toggle_row(
            s,
            Setting {
                key: "menu-show-pace",
                label: K::ShowPace,
                helper: Some(K::ShowPaceHelper),
                enabled: true,
            },
            settings.show_pace,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.show_pace = on),
        ),
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "menu-work-days",
                label: K::WorkDaysLabel,
                helper: None,
                enabled: true,
            },
            &work_day_options(s, work_days),
            &work_current,
            |s: &mut SettingsWin, id: &str| {
                let days = parse_work_days(id);
                s.update(move |c| c.weekly_progress_work_days = days);
            },
        ),
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "menu-workday-tick",
                label: K::WorkdayTickAppearanceLabel,
                helper: Some(K::WorkdayTickAppearanceHelper),
                enabled: tick_enabled,
            },
            &options(
                s,
                vec![
                    ("hidden", K::WorkdayTickHidden),
                    ("subtle", K::WorkdayTickSubtle),
                    ("high_contrast", K::WorkdayTickHighContrast),
                ],
            ),
            tick_current,
            |s: &mut SettingsWin, id: &str| {
                if let Some(style) = WorkdayTickStyle::parse(id) {
                    s.update(move |c| c.workday_tick_style = style);
                }
            },
        ),
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "menu-reset-times",
                label: K::ResetTimesLabel,
                helper: None,
                enabled: true,
            },
            &options(
                s,
                vec![
                    ("countdown", K::ResetTimesCountdown),
                    ("clock", K::ResetTimesClockTime),
                ],
            ),
            reset,
            |s: &mut SettingsWin, id: &str| {
                let relative = id == "countdown";
                s.update(move |c| c.reset_time_relative = relative);
            },
        ),
    ];
    group(s, "menu-usage", K::MenuUsageSectionTitle, fields)
}

fn windows_group(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.settings;
    let reset_button = action(
        "windows-reset-position",
        &s.t(K::TrayPanelResetPositionButton),
        false,
        |_s: &mut SettingsWin| {},
    );
    let fields = vec![
        toggle_row(
            s,
            Setting {
                key: "windows-panel-top",
                label: K::TrayPanelAlwaysOnTopLabel,
                helper: Some(K::TrayPanelAlwaysOnTopHelper),
                enabled: true,
            },
            settings.tray_panel_always_on_top,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.tray_panel_always_on_top = on),
        ),
        toggle_row(
            s,
            Setting {
                key: "windows-panel-movable",
                label: K::TrayPanelMovableLabel,
                helper: Some(K::TrayPanelMovableHelper),
                enabled: true,
            },
            settings.tray_panel_movable,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.tray_panel_movable = on),
        ),
        ui::field(
            "windows-reset-position-row",
            &s.t(K::TrayPanelResetPositionButton),
            None,
            reset_button,
        ),
        toggle_row(
            s,
            Setting {
                key: "windows-reset-exhausted",
                label: K::ShowResetWhenExhausted,
                helper: Some(K::ShowResetWhenExhaustedHelper),
                enabled: true,
            },
            settings.show_reset_when_exhausted,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.show_reset_when_exhausted = on),
        ),
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "windows-panel-style",
                label: K::PanelStyleLabel,
                helper: Some(K::PanelStyleHelper),
                enabled: true,
            },
            &options(
                s,
                vec![
                    ("classic", K::PanelStyleClassic),
                    ("modern", K::PanelStyleModern),
                ],
            ),
            settings.tray_panel_style.as_str(),
            |s: &mut SettingsWin, id: &str| {
                let next = id.to_owned();
                s.update(move |c| c.tray_panel_style = next);
            },
        ),
        stepper_row(
            s,
            Setting {
                key: "windows-panel-scale",
                label: K::PanelScaleLabel,
                helper: Some(K::PanelScaleHelper),
                enabled: true,
            },
            settings.tray_scale_percent,
            (100, 200),
            |s: &mut SettingsWin, v: u16| s.update(move |c| c.tray_scale_percent = v),
        ),
    ];
    group(s, "menu-windows", K::MenuWindowsSectionTitle, fields)
}

fn content_group(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.settings;
    let fields = vec![
        toggle_row(
            s,
            Setting {
                key: "content-highlight-hover",
                label: K::HighlightMenuCardsOnHoverLabel,
                helper: None,
                enabled: true,
            },
            settings.highlight_menu_cards_on_hover,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.highlight_menu_cards_on_hover = on),
        ),
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "content-overview-layout",
                label: K::OverviewLayoutLabel,
                helper: Some(K::OverviewLayoutHelper),
                enabled: true,
            },
            &options(
                s,
                vec![
                    ("detailed", K::OverviewLayoutDetailed),
                    ("compact", K::OverviewLayoutCompact),
                ],
            ),
            settings.overview_layout.as_str(),
            |s: &mut SettingsWin, id: &str| {
                let next = id.to_owned();
                s.update(move |c| c.overview_layout = next);
            },
        ),
        toggle_row(
            s,
            Setting {
                key: "content-token-accounts",
                label: K::ShowAllTokenAccountsLabel,
                helper: Some(K::ShowAllTokenAccountsHelper),
                enabled: true,
            },
            settings.show_all_token_accounts_in_menu,
            |s: &mut SettingsWin, on: bool| {
                s.update(move |c| c.show_all_token_accounts_in_menu = on)
            },
        ),
    ];
    group(s, "menu-content", K::MenuContentSectionTitle, fields)
}

fn sessions_group(s: &SettingsWin, k: &Kit) -> El {
    let settings = &s.settings;
    let sessions_on = settings.agent_sessions_enabled;
    let ssh_enabled = sessions_on && !settings.agent_sessions_local_only;
    let fields = vec![
        toggle_row(
            s,
            Setting {
                key: "sessions-stay-awake",
                label: K::AgentSessionsStayAwakeLabel,
                helper: Some(K::AgentSessionsStayAwakeHelper),
                enabled: true,
            },
            settings.stay_awake_enabled,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.stay_awake_enabled = on),
        ),
        toggle_row(
            s,
            Setting {
                key: "sessions-enabled",
                label: K::AgentSessionsEnableLabel,
                helper: Some(K::AgentSessionsEnableHelper),
                enabled: true,
            },
            sessions_on,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.agent_sessions_enabled = on),
        ),
        toggle_row(
            s,
            Setting {
                key: "sessions-local-only",
                label: K::AgentSessionsLocalOnlyLabel,
                helper: Some(K::AgentSessionsLocalOnlyHelper),
                enabled: sessions_on,
            },
            settings.agent_sessions_local_only,
            |s: &mut SettingsWin, on: bool| s.update(move |c| c.agent_sessions_local_only = on),
        ),
        ssh_row(s, k, ssh_enabled),
    ];
    group(s, "menu-agent-sessions", K::AgentSessionsTitle, fields)
}

fn cost_group(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.settings;
    let custom = s.panes.menu.custom_open;
    let period_current = if custom {
        CUSTOM_PERIOD.to_owned()
    } else {
        settings.cost_reporting_period.raw()
    };
    let mut fields = vec![
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "cost-summary-style",
                label: K::CostSummaryDisplayStyle,
                helper: Some(K::CostSummaryDisplayStyleHelper),
                enabled: true,
            },
            &options(
                s,
                vec![
                    ("compact", K::CostSummaryStyleCompact),
                    ("detailed", K::CostSummaryStyleDetailed),
                    ("hidden", K::CostSummaryStyleHidden),
                ],
            ),
            cost_summary_key(&settings.cost_summary_display_style),
            |s: &mut SettingsWin, id: &str| {
                if let Some(style) = cost_summary_from_key(id) {
                    s.update(move |c| c.cost_summary_display_style = style);
                }
            },
        ),
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "cost-period",
                label: K::CostPeriodHistoryWindow,
                helper: Some(K::CostPeriodHistoryWindowHelper),
                enabled: true,
            },
            &cost_period_options(s),
            &period_current,
            choose_cost_period,
        ),
    ];
    if custom {
        fields.push(custom_days_row(s, k));
    }
    group(
        s,
        "menu-cost-summary",
        K::MenuCostSummarySectionTitle,
        fields,
    )
}

fn float_group(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>) -> El {
    let settings = &s.settings;
    let on = settings.float_bar_enabled;
    let fields = vec![
        toggle_row(
            s,
            Setting {
                key: "float-enabled",
                label: K::FloatBarShowFloatingBar,
                helper: Some(K::FloatBarShowFloatingBarHelper),
                enabled: true,
            },
            on,
            |s: &mut SettingsWin, v: bool| s.update(move |c| c.float_bar_enabled = v),
        ),
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "float-orientation",
                label: K::FloatBarOrientation,
                helper: Some(K::FloatBarOrientationHelper),
                enabled: on,
            },
            &options(
                s,
                vec![
                    ("horizontal", K::FloatBarOrientationHorizontal),
                    ("vertical", K::FloatBarOrientationVertical),
                ],
            ),
            settings.float_bar_orientation.as_str(),
            |s: &mut SettingsWin, id: &str| {
                let next = id.to_owned();
                s.update(move |c| c.float_bar_orientation = next);
            },
        ),
        select_row(
            s,
            k,
            layer,
            Setting {
                key: "float-style",
                label: K::FloatBarStyle,
                helper: Some(K::FloatBarStyleHelper),
                enabled: on,
            },
            &options(
                s,
                vec![
                    ("floating", K::FloatBarStyleFloating),
                    ("taskbar", K::FloatBarStyleTaskbar),
                ],
            ),
            settings.float_bar_style.as_str(),
            |s: &mut SettingsWin, id: &str| {
                let next = id.to_owned();
                s.update(move |c| c.float_bar_style = next);
            },
        ),
        stepper_row(
            s,
            Setting {
                key: "float-opacity",
                label: K::FloatBarOpacity,
                helper: Some(K::FloatBarOpacityHelper),
                enabled: on,
            },
            u16::from(settings.float_bar_opacity),
            (30, 100),
            |s: &mut SettingsWin, v: u16| s.update(move |c| c.float_bar_opacity = v as u8),
        ),
        stepper_row(
            s,
            Setting {
                key: "float-size",
                label: K::FloatBarSize,
                helper: Some(K::FloatBarSizeHelper),
                enabled: on,
            },
            u16::from(settings.float_bar_scale),
            (75, 200),
            |s: &mut SettingsWin, v: u16| s.update(move |c| c.float_bar_scale = v as u8),
        ),
        toggle_row(
            s,
            Setting {
                key: "float-cost",
                label: K::FloatBarShowCost,
                helper: Some(K::FloatBarShowCostDescription),
                enabled: on,
            },
            settings.float_bar_show_cost,
            |s: &mut SettingsWin, v: bool| s.update(move |c| c.float_bar_show_cost = v),
        ),
        toggle_row(
            s,
            Setting {
                key: "float-reset-inline",
                label: K::FloatBarShowResetInline,
                helper: Some(K::FloatBarShowResetInlineHelper),
                enabled: on,
            },
            settings.float_bar_show_reset_inline,
            |s: &mut SettingsWin, v: bool| s.update(move |c| c.float_bar_show_reset_inline = v),
        ),
        toggle_row(
            s,
            Setting {
                key: "float-weekly",
                label: K::FloatBarShowWeekly,
                helper: Some(K::FloatBarShowWeeklyHelper),
                enabled: on,
            },
            settings.float_bar_show_weekly,
            |s: &mut SettingsWin, v: bool| s.update(move |c| c.float_bar_show_weekly = v),
        ),
        toggle_row(
            s,
            Setting {
                key: "float-provider-order",
                label: K::FloatBarUseProviderOrder,
                helper: Some(K::FloatBarUseProviderOrderHelper),
                enabled: on,
            },
            settings.float_bar_use_provider_order,
            |s: &mut SettingsWin, v: bool| s.update(move |c| c.float_bar_use_provider_order = v),
        ),
        toggle_row(
            s,
            Setting {
                key: "float-invert",
                label: K::FloatBarInvertColors,
                helper: Some(K::FloatBarInvertColorsHelper),
                enabled: on,
            },
            settings.float_bar_dark_text,
            |s: &mut SettingsWin, v: bool| s.update(move |c| c.float_bar_dark_text = v),
        ),
        toggle_row(
            s,
            Setting {
                key: "float-click-through",
                label: K::FloatBarClickThrough,
                helper: Some(K::FloatBarClickThroughHelper),
                enabled: on,
            },
            settings.float_bar_click_through,
            |s: &mut SettingsWin, v: bool| s.update(move |c| c.float_bar_click_through = v),
        ),
    ];
    group(s, "menu-float-bar", K::FloatBarSectionTitle, fields)
}

fn ssh_row(s: &SettingsWin, k: &Kit, enabled: bool) -> El {
    let stored = s.settings.agent_session_ssh_hosts.join(", ");
    let shown = s
        .panes
        .menu
        .ssh_draft
        .as_ref()
        .map_or_else(|| stored.clone(), |draft| draft.display_plain());
    let input = TextInput::new(&TextEdit::new(shown))
        .placeholder(SSH_PLACEHOLDER)
        .width(Some(220.0))
        .read_only(!enabled)
        .on_edit(move |s: &mut SettingsWin| {
            s.panes
                .menu
                .ssh_draft
                .get_or_insert_with(|| TextEdit::new(stored.clone()))
        })
        .on_submit(move |s: &mut SettingsWin, _tx: &mut Tx| commit_ssh_hosts(s))
        .on_blur(move |s: &mut SettingsWin, _tx: &mut Tx| commit_ssh_hosts(s))
        .build(k);
    let help = s.t(K::AgentSessionsSshHostsHelper);
    ui::field(
        "sessions-ssh-hosts-row",
        &s.t(K::AgentSessionsSshHostsLabel),
        Some(help.as_str()),
        input,
    )
}

fn custom_days_row(s: &SettingsWin, k: &Kit) -> El {
    let shown = s.panes.menu.custom_draft.as_ref().map_or_else(
        || DEFAULT_ROLLING_DAYS.to_string(),
        |draft| draft.display_plain(),
    );
    let input = TextInput::new(&TextEdit::new(shown))
        .placeholder("")
        .width(Some(80.0))
        .read_only(false)
        .on_edit(|s: &mut SettingsWin| {
            s.panes
                .menu
                .custom_draft
                .get_or_insert_with(|| TextEdit::new(DEFAULT_ROLLING_DAYS.to_string()))
        })
        .on_submit(|s: &mut SettingsWin, _tx: &mut Tx| commit_custom_days(s))
        .on_blur(|s: &mut SettingsWin, _tx: &mut Tx| commit_custom_days(s))
        .build(k);
    ui::field(
        "cost-custom-days-row",
        &s.t(K::CostPeriodCustomDays),
        None,
        input,
    )
}

fn commit_ssh_hosts(s: &mut SettingsWin) {
    let Some(draft) = s.panes.menu.ssh_draft.take() else {
        return;
    };
    let hosts = parse_ssh_hosts(&draft.display_plain());
    if hosts != s.settings.agent_session_ssh_hosts {
        s.update(move |c| c.agent_session_ssh_hosts = hosts);
    }
}

fn commit_custom_days(s: &mut SettingsWin) {
    let Some(draft) = s.panes.menu.custom_draft.as_ref() else {
        return;
    };
    let Some(period) = parse_custom_days(&draft.display_plain()) else {
        return;
    };
    s.panes.menu.custom_draft = None;
    s.panes.menu.custom_open = false;
    s.update(move |c| c.cost_reporting_period = period);
}

fn choose_cost_period(s: &mut SettingsWin, id: &str) {
    if id == CUSTOM_PERIOD {
        let seed = match s.settings.cost_reporting_period {
            CostReportingPeriod::Rolling(days) => days,
            _ => DEFAULT_ROLLING_DAYS,
        };
        s.panes.menu.custom_open = true;
        s.panes.menu.custom_draft = Some(TextEdit::new(seed.to_string()));
        return;
    }
    if let Some(period) = CostReportingPeriod::parse(id) {
        s.panes.menu.custom_open = false;
        s.panes.menu.custom_draft = None;
        s.update(move |c| c.cost_reporting_period = period);
    }
}

/// Lists \`(id, label)\` pairs for a select, in the order given.
fn options(s: &SettingsWin, pairs: Vec<(&str, K)>) -> Vec<(String, String)> {
    pairs
        .into_iter()
        .map(|(id, key)| (id.to_owned(), s.t(key)))
        .collect()
}

fn work_day_options(s: &SettingsWin, current: Option<u8>) -> Vec<(String, String)> {
    let mut choices = vec![(String::new(), s.t(K::Automatic))];
    for day in work_day_values(current) {
        let number = day.to_string();
        let label = s.tf(K::WorkDaysCount, &[number.as_str()]);
        choices.push((number, label));
    }
    choices
}

fn work_day_values(current: Option<u8>) -> Vec<u8> {
    let mut days = WORK_DAY_CHOICES.to_vec();
    if let Some(day) = current {
        if !days.contains(&day) {
            days.push(day);
        }
    }
    days.sort_unstable();
    days
}

fn parse_work_days(raw: &str) -> Option<u8> {
    raw.trim()
        .parse::<u8>()
        .ok()
        .filter(|days| (1..=WEEKLY_PROGRESS_WORK_DAYS_MAX).contains(days))
}

fn tick_id(style: &WorkdayTickStyle) -> &'static str {
    match style {
        WorkdayTickStyle::Hidden => "hidden",
        WorkdayTickStyle::Subtle => "subtle",
        WorkdayTickStyle::HighContrast => "high_contrast",
    }
}

fn cost_period_options(s: &SettingsWin) -> Vec<(String, String)> {
    let mut choices: Vec<(String, String)> = cost_period_values(&s.settings.cost_reporting_period)
        .iter()
        .map(|period| (period.raw(), cost_period_label(s, period)))
        .collect();
    choices.push((CUSTOM_PERIOD.to_owned(), s.t(K::CostPeriodCustom)));
    choices
}

/// The preset periods, with the current period added once if it is not a preset.
fn cost_period_values(current: &CostReportingPeriod) -> Vec<CostReportingPeriod> {
    let mut values = vec![
        CostReportingPeriod::rolling(7),
        CostReportingPeriod::rolling(30),
        CostReportingPeriod::rolling(90),
        CostReportingPeriod::MonthToDate,
        CostReportingPeriod::AllAvailable,
    ];
    let current_raw = current.raw();
    if values.iter().all(|value| value.raw() != current_raw) {
        if let Some(period) = CostReportingPeriod::parse(&current_raw) {
            values.insert(values.len() - 1, period);
        }
    }
    values
}

fn cost_period_label(s: &SettingsWin, period: &CostReportingPeriod) -> String {
    match period {
        CostReportingPeriod::Rolling(days) => {
            let days = days.to_string();
            s.tf(K::CostPeriodLastDays, &[days.as_str()])
        }
        CostReportingPeriod::MonthToDate => s.t(K::CostPeriodMonthToDate),
        CostReportingPeriod::AllAvailable => s.t(K::CostPeriodAll),
    }
}

/// Accepts whole days from 1 to MAX_ROLLING_DAYS; anything else is rejected.
fn parse_custom_days(raw: &str) -> Option<CostReportingPeriod> {
    let days = raw.trim().parse::<u32>().ok()?;
    (1..=MAX_ROLLING_DAYS)
        .contains(&days)
        .then(|| CostReportingPeriod::rolling(days))
}

fn parse_ssh_hosts(raw: &str) -> Vec<String> {
    raw.split([',', '\n'])
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .collect()
}

fn cost_summary_key(style: &CostSummaryDisplayStyle) -> &'static str {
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

/// Snaps a raw slider position to the nearest STEP and keeps it inside lo..=hi.
fn slider_snap(raw: f32, lo: u16, hi: u16) -> u16 {
    let step = f32::from(STEP);
    ((raw / step).round() * step).clamp(f32::from(lo), f32::from(hi)) as u16
}

fn group(s: &SettingsWin, key: &str, title: K, fields: Vec<El>) -> El {
    let title = s.t(title);
    ui::group(key, Some(title.as_str()), fields, None)
}

/// A labelled row: the control on the right, label and helper text on the left.
fn field_for(s: &SettingsWin, setting: Setting<'_>, control: El) -> El {
    let Setting {
        key, label, helper, ..
    } = setting;
    let help = helper.map(|h| s.t(h));
    ui::field(&format!("{key}-row"), &s.t(label), help.as_deref(), control)
}

fn toggle_row(
    s: &SettingsWin,
    setting: Setting<'_>,
    on: bool,
    flip: fn(&mut SettingsWin, bool),
) -> El {
    let control = switch(setting.key, on, setting.enabled, flip);
    field_for(s, setting, control)
}

fn select_row(
    s: &SettingsWin,
    k: &Kit,
    layer: &mut Vec<El>,
    setting: Setting<'_>,
    options: &[(String, String)],
    current: &str,
    choose: fn(&mut SettingsWin, &str),
) -> El {
    let control = if setting.enabled {
        ui::select(k, layer, setting.key, options, current, choose)
    } else {
        static_value(setting.key, options, current)
    };
    field_for(s, setting, control)
}

fn stepper_row(
    s: &SettingsWin,
    setting: Setting<'_>,
    value: u16,
    range: (u16, u16),
    set: fn(&mut SettingsWin, u16),
) -> El {
    let control = stepper(setting.key, value, range, setting.enabled, set);
    field_for(s, setting, control)
}

/// An on/off switch. A switch that can't be changed right now is drawn dimmed and takes no input.
fn switch(key: &str, on: bool, enabled: bool, flip: fn(&mut SettingsWin, bool)) -> El {
    if enabled {
        return ui::toggle(key, on, flip);
    }
    let p = ui::pal();
    el().key(key.to_owned())
        .role("switch")
        .checked(on)
        .size(32.0, 18.0)
        .radius(9.0)
        .fill(ui::tint(0.04))
        .child(
            el().key("knob")
                .size(14.0, 14.0)
                .absolute(if on { 16.0 } else { 2.0 }, 2.0)
                .radius(7.0)
                .fill(p.control.alpha(0.4)),
        )
}

/// A text button. When enabled is false it is dimmed and takes no input.
fn action(
    key: &str,
    label: &str,
    enabled: bool,
    on: impl Fn(&mut SettingsWin) + Send + Sync + 'static,
) -> El {
    let p = ui::pal();
    let text_color = if enabled { p.text } else { p.text.alpha(0.4) };
    let mut button = el()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .px(12.0)
        .py(5.0)
        .radius(6.0)
        .fill(if enabled {
            ui::tint(0.08)
        } else {
            ui::tint(0.04)
        });
    if enabled {
        button = button
            .focusable(true)
            .hover(ui::tint(0.14))
            .on_press(move |s: &mut SettingsWin| on(s));
    }
    button.child(
        text(label)
            .key("label")
            .font(TextStyle::new(12.5, 600.0))
            .color(text_color)
            .a11y_hidden(),
    )
}

/// A value with -/+ buttons that move it by STEP inside range. Stands in for a slider.
fn stepper(
    key: &str,
    value: u16,
    range: (u16, u16),
    enabled: bool,
    set: fn(&mut SettingsWin, u16),
) -> El {
    let (lo, hi) = range;
    let p = ui::pal();
    let down = slider_snap(f32::from(value) - f32::from(STEP), lo, hi);
    let up = slider_snap(f32::from(value) + f32::from(STEP), lo, hi);
    let shown = format!("{value}%");
    row()
        .key(key.to_owned())
        .gap(8.0)
        .center_y()
        .child(action(
            &format!("{key}-down"),
            "-",
            enabled && value > lo,
            move |s: &mut SettingsWin| set(s, down),
        ))
        .child(
            text(shown)
                .key("value")
                .font(TextStyle::new(12.5, 600.0))
                .color(if enabled { p.text } else { p.text.alpha(0.4) }),
        )
        .child(action(
            &format!("{key}-up"),
            "+",
            enabled && value < hi,
            move |s: &mut SettingsWin| set(s, up),
        ))
}

/// A select that can't be changed right now: its current option, dimmed.
fn static_value(key: &str, options: &[(String, String)], current: &str) -> El {
    let p = ui::pal();
    let shown = options
        .iter()
        .find(|(id, _)| id.as_str() == current)
        .map_or_else(String::new, |(_, label)| label.clone());
    el().key(key.to_owned())
        .role("combobox")
        .label(shown.as_str())
        .px(10.0)
        .py(5.0)
        .radius(6.0)
        .fill(ui::tint(0.04))
        .child(
            text(shown.as_str())
                .key("label")
                .font(TextStyle::new(12.5, 400.0))
                .color(p.text.alpha(0.4))
                .a11y_hidden(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_hosts_split_on_commas_and_newlines() {
        assert_eq!(
            parse_ssh_hosts("a@x, b@y\n c@z ,"),
            vec!["a@x", "b@y", "c@z"]
        );
    }

    #[test]
    fn work_days_parse_accepts_one_to_seven_only() {
        assert_eq!(parse_work_days("1"), Some(1));
        assert_eq!(parse_work_days("7"), Some(7));
        for raw in ["", "0", "8", "abc"] {
            assert_eq!(parse_work_days(raw), None, "{raw}");
        }
    }

    #[test]
    fn work_day_values_keep_a_custom_current_value_once() {
        assert_eq!(work_day_values(None), vec![4, 5, 6, 7]);
        assert_eq!(work_day_values(Some(4)), vec![4, 5, 6, 7]);
        assert_eq!(work_day_values(Some(2)), vec![2, 4, 5, 6, 7]);
    }

    #[test]
    fn slider_values_snap_to_five_within_bounds() {
        assert_eq!(slider_snap(47.0, 30, 100), 45);
        assert_eq!(slider_snap(0.0, 30, 100), 30);
        assert_eq!(slider_snap(500.0, 30, 100), 100);
    }

    #[test]
    fn custom_days_accept_one_to_365_only() {
        for raw in ["0", "", "abc", "366"] {
            assert!(parse_custom_days(raw).is_none(), "{raw}");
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
        for key in ["compact", "detailed", "hidden"] {
            let style = cost_summary_from_key(key).expect("known key");
            assert_eq!(cost_summary_key(&style), key);
        }
    }

    #[test]
    fn cost_period_values_include_presets_and_current() {
        assert_eq!(
            cost_period_values(&CostReportingPeriod::rolling(30)).len(),
            5
        );
        let values = cost_period_values(&CostReportingPeriod::rolling(45));
        assert_eq!(values.len(), 6);
        assert!(
            values
                .iter()
                .any(|v| matches!(v, CostReportingPeriod::Rolling(45)))
        );
    }
}
