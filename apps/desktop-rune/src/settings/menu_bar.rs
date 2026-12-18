//! Menu bar. Owned by piece C5; see `settings/mod.rs` for the frozen contract.
use codexbar::core::ProviderId;
use codexbar::locale::LocaleKey as K;
use codexbar::settings::{
    MERGED_OVERVIEW_PROVIDER_LIMIT, MenuBarIconStyle, TrayIconMode, normalize_provider_order,
};
use rune::{Color, Cx, El, Tx, col, el};
use rune_kit::{Dialog, Kit};

use crate::settings::{SettingsWin, ui};

/// This pane's own UI state (open popups, text being edited, scroll). Only this piece edits it.
#[derive(Default)]
pub struct State {
    /// The overview provider sheet is open.
    pub overview_open: bool,
}

const OVERVIEW_LIMIT: usize = MERGED_OVERVIEW_PROVIDER_LIMIT;

/// The providers the overview shows: saved picks in tray order, or the first few when none match.
fn effective_overview_selection(ordered: &[String], selection: &[String]) -> Vec<String> {
    let picked: Vec<String> = ordered
        .iter()
        .filter(|id| selection.contains(*id))
        .cloned()
        .collect();
    let base = if picked.is_empty() {
        ordered.to_vec()
    } else {
        picked
    };
    base.into_iter().take(OVERVIEW_LIMIT).collect()
}

/// True when no saved pick matches an enabled provider, so the default first few are shown.
fn overview_is_default(ordered: &[String], selection: &[String]) -> bool {
    !ordered.iter().any(|id| selection.contains(id))
}

/// The new saved selection after one overview switch, in tray order.
fn toggle_overview_provider(
    ordered: &[String],
    selection: &[String],
    id: &str,
    checked: bool,
) -> Vec<String> {
    let mut current = effective_overview_selection(ordered, selection);
    if checked {
        if current.len() < OVERVIEW_LIMIT && !current.iter().any(|c| c == id) {
            current.push(id.to_string());
        }
    } else {
        current.retain(|c| c != id);
    }
    ordered
        .iter()
        .filter(|o| current.contains(*o))
        .cloned()
        .collect()
}

/// Providers offered for a stacked slot: every enabled provider except `exclude`.
fn stacked_choices(enabled: &[String], exclude: &str) -> Vec<String> {
    enabled
        .iter()
        .filter(|id| id.as_str() != exclude)
        .cloned()
        .collect()
}

/// Options for a stacked slot: the Automatic entry (empty id), then the other enabled providers.
fn stacked_options(automatic: &str, enabled: &[String], exclude: &str) -> Vec<(String, String)> {
    std::iter::once((String::new(), automatic.to_string()))
        .chain(stacked_choices(enabled, exclude).into_iter().map(|id| {
            let label = provider_label(&id);
            (id, label)
        }))
        .collect()
}

fn provider_label(id: &str) -> String {
    ProviderId::from_cli_name(id)
        .map(|p| p.display_name().to_string())
        .unwrap_or_else(|| id.to_string())
}

fn non_empty(v: &str) -> Option<String> {
    (!v.is_empty()).then(|| v.to_string())
}

fn stacked_mode(s: &SettingsWin) -> bool {
    matches!(s.settings.tray_icon_mode, TrayIconMode::Stacked)
}

fn enabled_in_order(s: &SettingsWin) -> Vec<String> {
    normalize_provider_order(&s.settings.provider_order)
        .into_iter()
        .filter(|id| s.settings.enabled_providers.contains(id))
        .collect()
}

fn set_icon_style(s: &mut SettingsWin, id: &str) {
    if stacked_mode(s) {
        return;
    }
    if let Some(style) = MenuBarIconStyle::parse(id) {
        s.update(move |st| st.menu_bar_icon_style = style);
    }
}

fn set_color_pace(s: &mut SettingsWin, on: bool) {
    s.update(move |st| st.menu_bar_color_pace = on);
}

fn set_color_by_provider(s: &mut SettingsWin, on: bool) {
    s.update(move |st| st.menu_bar_color_by_provider = on);
}

fn set_pace_sign(s: &mut SettingsWin, id: &str) {
    let reserve = id == "reserve";
    s.update(move |st| st.menu_bar_pace_reserve_positive = reserve);
}

fn set_promote(s: &mut SettingsWin, on: bool) {
    s.update(move |st| st.promote_tray_icon = on);
}

fn set_combined_style(s: &mut SettingsWin, id: &str) {
    let stacked = id == "stacked";
    s.update(move |st| {
        if stacked {
            st.tray_icon_mode = TrayIconMode::Stacked;
        } else if matches!(st.tray_icon_mode, TrayIconMode::Stacked) {
            st.tray_icon_mode = TrayIconMode::Single;
        }
    });
}

fn set_show_every(s: &mut SettingsWin, on: bool) {
    if stacked_mode(s) {
        return;
    }
    let mode = if on {
        TrayIconMode::PerProvider
    } else {
        TrayIconMode::Single
    };
    s.update(move |st| st.tray_icon_mode = mode);
}

fn set_stacked_top(s: &mut SettingsWin, id: &str) {
    let next = non_empty(id);
    s.update(move |st| st.stacked_tray_top_provider = next);
}

fn set_stacked_bottom(s: &mut SettingsWin, id: &str) {
    let next = non_empty(id);
    s.update(move |st| st.stacked_tray_bottom_provider = next);
}

fn set_switcher_rows(s: &mut SettingsWin, id: &str) {
    let icons = id == "icons";
    s.update(move |st| st.switcher_shows_icons = icons);
}

fn set_prefer_highest(s: &mut SettingsWin, on: bool) {
    if stacked_mode(s) {
        return;
    }
    s.update(move |st| st.menu_bar_shows_highest_usage = on);
}

fn set_overview_all(s: &mut SettingsWin, on: bool) {
    s.update(move |st| st.merged_overview_all_accounts = on);
}

fn open_overview(s: &mut SettingsWin, _tx: &mut Tx) {
    s.panes.menu_bar.overview_open = true;
}

fn close_overview(s: &mut SettingsWin, _tx: &mut Tx) {
    s.panes.menu_bar.overview_open = false;
}

/// Dims a control that does nothing in the current mode; its write is a no-op too.
fn dimmed(control: El, off: bool) -> El {
    if off { control.opacity(0.45) } else { control }
}

fn icon_group(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>) -> El {
    let stacked = stacked_mode(s);
    let style_id = s.settings.menu_bar_icon_style.as_str().to_string();
    let style_options = vec![
        (
            MenuBarIconStyle::Bars.as_str().to_string(),
            s.t(K::MenuBarIconStyleBars),
        ),
        (
            MenuBarIconStyle::Percent.as_str().to_string(),
            s.t(K::MenuBarIconStylePercent),
        ),
        (
            MenuBarIconStyle::StackedBars.as_str().to_string(),
            s.t(K::MenuBarIconStyleStackedBars),
        ),
    ];
    let style = ui::select(
        k,
        layer,
        "menu-bar-icon-style",
        &style_options,
        &style_id,
        set_icon_style,
    );
    let pace_sign_options = vec![
        ("ahead".to_string(), s.t(K::PaceSignAheadPositive)),
        ("reserve".to_string(), s.t(K::PaceSignReservePositive)),
    ];
    let pace_sign_current = if s.settings.menu_bar_pace_reserve_positive {
        "reserve"
    } else {
        "ahead"
    };
    let pace_sign = ui::select(
        k,
        layer,
        "menu-bar-pace-sign",
        &pace_sign_options,
        pace_sign_current,
        set_pace_sign,
    );
    let fields = vec![
        ui::field(
            "menu-bar-icon-style",
            &s.t(K::MenuBarIconStyleLabel),
            Some(&s.t(K::MenuBarIconStyleHelper)),
            dimmed(style, stacked),
        ),
        ui::field(
            "menu-bar-color-pace",
            &s.t(K::ColorPaceInTray),
            Some(&s.t(K::ColorPaceInTrayHelper)),
            ui::toggle(
                "menu-bar-color-pace-switch",
                s.settings.menu_bar_color_pace,
                set_color_pace,
            ),
        ),
        ui::field(
            "menu-bar-color-by-provider",
            &s.t(K::ColorByProviderInTray),
            Some(&s.t(K::ColorByProviderInTrayHelper)),
            ui::toggle(
                "menu-bar-color-by-provider-switch",
                s.settings.menu_bar_color_by_provider,
                set_color_by_provider,
            ),
        ),
        ui::field(
            "menu-bar-pace-sign",
            &s.t(K::PaceSignLabel),
            Some(&s.t(K::PaceSignHelper)),
            pace_sign,
        ),
        ui::field(
            "menu-bar-promote-tray",
            &s.t(K::PromoteTrayIconLabel),
            Some(&s.t(K::PromoteTrayIconHelper)),
            ui::toggle(
                "menu-bar-promote-tray-switch",
                s.settings.promote_tray_icon,
                set_promote,
            ),
        ),
    ];
    ui::group(
        "menu-bar-icon",
        Some(&s.t(K::MenuBarIconSectionTitle)),
        fields,
        None,
    )
}

fn combined_group(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>, enabled: &[String]) -> El {
    let stacked = stacked_mode(s);
    let style_options = vec![
        ("switcher".to_string(), s.t(K::CombinedIconStyleSwitcher)),
        ("stacked".to_string(), s.t(K::CombinedIconStyleStacked)),
    ];
    let style_current = if stacked { "stacked" } else { "switcher" };
    let style = ui::select(
        k,
        layer,
        "menu-bar-combined-style",
        &style_options,
        style_current,
        set_combined_style,
    );
    let mut fields = vec![ui::field(
        "menu-bar-combined-style",
        &s.t(K::CombinedIconStyleLabel),
        None,
        style,
    )];
    if stacked {
        let top = s
            .settings
            .stacked_tray_top_provider
            .clone()
            .unwrap_or_default();
        let bottom = s
            .settings
            .stacked_tray_bottom_provider
            .clone()
            .unwrap_or_default();
        let top_options = stacked_options(&s.t(K::Automatic), enabled, &bottom);
        let bottom_options = stacked_options(&s.t(K::Automatic), enabled, &top);
        let top_select = ui::select(
            k,
            layer,
            "menu-bar-stacked-top",
            &top_options,
            &top,
            set_stacked_top,
        );
        let bottom_select = ui::select(
            k,
            layer,
            "menu-bar-stacked-bottom",
            &bottom_options,
            &bottom,
            set_stacked_bottom,
        );
        fields.push(ui::field(
            "menu-bar-stacked-top",
            &s.t(K::StackedTrayTopProvider),
            None,
            top_select,
        ));
        fields.push(ui::field(
            "menu-bar-stacked-bottom",
            &s.t(K::StackedTrayBottomProvider),
            None,
            bottom_select,
        ));
    }
    fields.push(ui::field(
        "menu-bar-show-every",
        &s.t(K::ShowEveryProviderInTrayMenuLabel),
        Some(&s.t(K::ShowEveryProviderInTrayMenuHelper)),
        dimmed(
            ui::toggle(
                "menu-bar-show-every-switch",
                matches!(s.settings.tray_icon_mode, TrayIconMode::PerProvider),
                set_show_every,
            ),
            stacked,
        ),
    ));
    let rows_options = vec![
        ("icons".to_string(), s.t(K::SwitcherRowsProviderIcons)),
        ("weekly".to_string(), s.t(K::SwitcherRowsWeeklyProgress)),
    ];
    let rows_current = if s.settings.switcher_shows_icons {
        "icons"
    } else {
        "weekly"
    };
    let rows = ui::select(
        k,
        layer,
        "menu-bar-switcher-rows",
        &rows_options,
        rows_current,
        set_switcher_rows,
    );
    fields.push(ui::field(
        "menu-bar-switcher-rows",
        &s.t(K::SwitcherRowsLabel),
        None,
        rows,
    ));
    fields.push(ui::field(
        "menu-bar-prefer-highest",
        &s.t(K::PreferHighestUsage),
        Some(&s.t(K::PreferHighestUsageHelper)),
        dimmed(
            ui::toggle(
                "menu-bar-prefer-highest-switch",
                s.settings.menu_bar_shows_highest_usage,
                set_prefer_highest,
            ),
            stacked,
        ),
    ));
    fields.push(overview_field(s, enabled));
    fields.push(ui::field(
        "menu-bar-overview-all",
        &s.t(K::OverviewAllAccountsLabel),
        Some(&s.t(K::OverviewAllAccountsHelper)),
        ui::toggle(
            "menu-bar-overview-all-switch",
            s.settings.merged_overview_all_accounts,
            set_overview_all,
        ),
    ));
    ui::group(
        "menu-bar-combined",
        Some(&s.t(K::CombinedIconSectionTitle)),
        fields,
        None,
    )
}

fn overview_field(s: &SettingsWin, enabled: &[String]) -> El {
    let saved = &s.settings.merged_overview_selected_providers;
    let summary = if overview_is_default(enabled, saved) {
        let limit = OVERVIEW_LIMIT.to_string();
        s.tf(K::OverviewProvidersDefaultSummary, &[limit.as_str()])
    } else {
        effective_overview_selection(enabled, saved)
            .iter()
            .map(|id| provider_label(id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let button = ui::button(
        "menu-bar-overview-open",
        &s.t(K::OverviewProvidersConfigure),
        false,
        open_overview,
    )
    .disabled(enabled.is_empty());
    ui::field(
        "menu-bar-overview",
        &s.t(K::OverviewProvidersLabel),
        Some(&summary),
        button,
    )
}

fn overview_row(enabled: &[String], selection: &[String], id: &str) -> El {
    let shown = effective_overview_selection(enabled, selection);
    let on = shown.iter().any(|c| c == id);
    let locked = !on && shown.len() >= OVERVIEW_LIMIT;
    let p = ui::pal();
    let track = if on { p.accent } else { ui::tint(0.16) };
    let knob = if on { Color::srgb(0xffffff) } else { p.control };
    let owned_enabled = enabled.to_vec();
    let saved = selection.to_vec();
    let target = id.to_string();
    let switch = el()
        .key(format!("overview-switch-{id}"))
        .role("switch")
        .checked(on)
        .focusable(true)
        .size(32.0, 18.0)
        .radius(9.0)
        .fill(track)
        .disabled(locked)
        .on_press(move |app: &mut SettingsWin| {
            let next = toggle_overview_provider(&owned_enabled, &saved, &target, !on);
            app.update(move |st| st.merged_overview_selected_providers = next);
        })
        .child(
            el().key("knob")
                .size(14.0, 14.0)
                .absolute(if on { 16.0 } else { 2.0 }, 2.0)
                .radius(7.0)
                .fill(knob),
        );
    ui::field(
        &format!("overview-row-{id}"),
        &provider_label(id),
        None,
        switch,
    )
}

fn overview_sheet(s: &SettingsWin, k: &Kit, layer: &mut Vec<El>, enabled: &[String]) {
    let saved = &s.settings.merged_overview_selected_providers;
    let limit = OVERVIEW_LIMIT.to_string();
    let title = s.tf(K::OverviewProvidersChooseUpTo, &[limit.as_str()]);
    let mut dialog = Dialog::new("menu-bar-overview", title)
        .open(true)
        .modal(true)
        .click_outside(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .footer(ui::button(
            "menu-bar-overview-done",
            &s.t(K::DialogDone),
            true,
            close_overview,
        ))
        .on_close(|app: &mut SettingsWin| app.panes.menu_bar.overview_open = false);
    for id in enabled {
        dialog = dialog.child(overview_row(enabled, saved, id));
    }
    dialog.build(k, layer);
}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    let enabled = enabled_in_order(s);
    let icon = icon_group(s, k, layer);
    let combined = combined_group(s, k, layer, &enabled);
    if s.panes.menu_bar.overview_open && !enabled.is_empty() {
        overview_sheet(s, k, layer, &enabled);
    }
    col()
        .key("menu-bar")
        .gap(16.0)
        .children(vec![icon, combined])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    fn eight() -> Vec<String> {
        ids(&["a", "b", "c", "d", "e", "f", "g", "h"])
    }

    #[test]
    fn empty_selection_shows_first_six_and_is_default() {
        let all = eight();
        assert_eq!(
            effective_overview_selection(&all, &[]),
            ids(&["a", "b", "c", "d", "e", "f"])
        );
        assert!(overview_is_default(&all, &[]));
    }

    #[test]
    fn selection_keeps_provider_order() {
        let all = eight();
        assert_eq!(
            effective_overview_selection(&all, &ids(&["d", "b"])),
            ids(&["b", "d"])
        );
        assert!(!overview_is_default(&all, &ids(&["d", "b"])));
    }

    #[test]
    fn unmatched_selection_falls_back_to_default() {
        let all = eight();
        assert_eq!(
            effective_overview_selection(&all, &ids(&["zz"])),
            ids(&["a", "b", "c", "d", "e", "f"])
        );
        assert!(overview_is_default(&all, &ids(&["zz"])));
    }

    #[test]
    fn effective_selection_is_capped() {
        assert_eq!(effective_overview_selection(&eight(), &eight()).len(), 6);
    }

    #[test]
    fn unchecking_from_default_removes_that_provider() {
        assert_eq!(
            toggle_overview_provider(&eight(), &[], "a", false),
            ids(&["b", "c", "d", "e", "f"])
        );
    }

    #[test]
    fn checking_adds_below_cap_and_is_ignored_when_full() {
        assert_eq!(
            toggle_overview_provider(&eight(), &ids(&["a"]), "c", true),
            ids(&["a", "c"])
        );
        assert_eq!(
            toggle_overview_provider(&eight(), &[], "g", true),
            ids(&["a", "b", "c", "d", "e", "f"])
        );
    }

    #[test]
    fn stacked_choices_skip_the_other_slot() {
        assert_eq!(
            stacked_choices(&ids(&["a", "b", "c"]), "b"),
            ids(&["a", "c"])
        );
    }
}
