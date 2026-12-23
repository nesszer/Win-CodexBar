//! MenuBar pane (apps/desktop-tauri/src/surfaces/settings/tabs/MenuBarTab.tsx).
//!
//! Ported: both groups with every control, wired to the same settings fields in
//! the same order. Icon group: icon style, pace colour, provider colour, pace
//! sign, promote tray icon. Combined group: icon mode, stacked top and bottom
//! providers (shown only in stacked mode), show every provider, switcher rows,
//! prefer highest usage, overview providers (with its choose-up-to sheet) and
//! overview all accounts.
//!
//! Promote tray icon: `codexbar::tray::visibility::support_status()` is the pin
//! probe. When it is not supported (other OSes, Windows 10), the toggle is dimmed,
//! ignores clicks, and shows the unsupported hint. No
//! "saving" disabled state: writes are synchronous, so no save is in flight.
//! Escape closes the overview sheet through the sheet's own focus handle.
//! Disabled controls are dimmed and their writes are no-ops, because the
//! shared `select` and `toggle` helpers take no disabled parameter.

use super::*;
use codexbar::core::ProviderId;
use codexbar::settings::{
    MERGED_OVERVIEW_PROVIDER_LIMIT, MenuBarIconStyle, Settings, TrayIconMode,
    normalize_provider_order,
};

/// Tauri's merged overview cap (`MERGED_OVERVIEW_PROVIDER_LIMIT`).
const OVERVIEW_LIMIT: usize = MERGED_OVERVIEW_PROVIDER_LIMIT;

/// Per-window state for this pane.
pub(crate) struct MenuBarState {
    /// The "choose up to N providers" sheet is open.
    overview_open: bool,
    /// Focus handle for the overview sheet, so Escape reaches its key handler.
    overview_focus: Option<FocusHandle>,
}

impl MenuBarState {
    pub(crate) fn new(_cx: &mut Context<SettingsView>) -> Self {
        Self {
            overview_open: false,
            overview_focus: None,
        }
    }
}

/// The overview providers in effect: the selected ones in `ordered` order, or the
/// first providers in `ordered` when none of the selection is enabled. Capped.
pub(crate) fn effective_overview_selection(
    ordered: &[String],
    selection: &[String],
) -> Vec<String> {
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

/// True when no saved overview choice is enabled, so the default first providers show.
pub(crate) fn overview_is_default(ordered: &[String], selection: &[String]) -> bool {
    !ordered.iter().any(|id| selection.contains(id))
}

/// Tauri `toggleOverviewProvider`: checking adds the provider while below the cap,
/// unchecking removes it. Returns the new saved selection in `ordered` order.
pub(crate) fn toggle_overview_provider(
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
pub(crate) fn stacked_choices(enabled: &[String], exclude: &str) -> Vec<String> {
    enabled
        .iter()
        .filter(|id| id.as_str() != exclude)
        .cloned()
        .collect()
}

/// Enabled providers in the user's order (Tauri `enabledInOrder`).
fn enabled_in_order(s: &Settings) -> Vec<String> {
    normalize_provider_order(&s.provider_order)
        .into_iter()
        .filter(|id| s.enabled_providers.contains(id))
        .collect()
}

fn provider_label(id: &str) -> String {
    ProviderId::from_cli_name(id)
        .map(|p| p.display_name().to_string())
        .unwrap_or_else(|| id.to_string())
}

fn stacked_mode(this: &SettingsView) -> bool {
    matches!(this.settings.tray_icon_mode, TrayIconMode::Stacked)
}

fn non_empty(v: &str) -> Option<String> {
    (!v.is_empty()).then(|| v.to_string())
}

/// Options for a stacked slot: "Automatic" (empty value) plus the choices.
fn stacked_options(
    automatic: SharedString,
    enabled: &[String],
    exclude: &str,
) -> Vec<(String, SharedString)> {
    std::iter::once((String::new(), automatic))
        .chain(
            stacked_choices(enabled, exclude)
                .into_iter()
                .map(|id| (id.clone(), SharedString::from(provider_label(&id)))),
        )
        .collect()
}

fn dimmed(control: AnyElement, off: bool) -> AnyElement {
    div()
        .when(off, |d| d.opacity(0.45))
        .child(control)
        .into_any_element()
}

impl SettingsView {
    /// Runs on every render before layout. Nothing to load: all values come from settings.
    pub(crate) fn menu_bar_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn menu_bar_pane(&self, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let s = &self.settings;
        let t = |k: K| self.t(k);
        let enabled = enabled_in_order(s);
        let sheet_open = self.menu_bar.overview_open && !enabled.is_empty();
        let covered = cover_if(sheet_open);
        let stacked = stacked_mode(self);
        let selection =
            effective_overview_selection(&enabled, &s.merged_overview_selected_providers);

        // Icon group (MenuBarIconSectionTitle).
        let style = self.select(
            "menu-bar-icon-style",
            vec![
                ("bars".to_string(), t(K::MenuBarIconStyleBars)),
                ("percent".to_string(), t(K::MenuBarIconStylePercent)),
                ("stackedBars".to_string(), t(K::MenuBarIconStyleStackedBars)),
            ],
            s.menu_bar_icon_style.as_str(),
            |this, v, cx| {
                if stacked_mode(this) {
                    return;
                }
                if let Some(style) = MenuBarIconStyle::parse(v) {
                    this.update(cx, move |s| s.menu_bar_icon_style = style);
                }
            },
            cx,
        );
        let color_pace = self.toggle(
            "menu-bar-color-pace",
            t(K::ColorPaceInTray),
            s.menu_bar_color_pace,
            |this, on, cx| this.update(cx, move |s| s.menu_bar_color_pace = on),
            cx,
        );
        let color_provider = self.toggle(
            "menu-bar-color-by-provider",
            t(K::ColorByProviderInTray),
            s.menu_bar_color_by_provider,
            |this, on, cx| this.update(cx, move |s| s.menu_bar_color_by_provider = on),
            cx,
        );
        let pace_sign = self.select(
            "menu-bar-pace-sign",
            vec![
                ("ahead".to_string(), t(K::PaceSignAheadPositive)),
                ("reserve".to_string(), t(K::PaceSignReservePositive)),
            ],
            if s.menu_bar_pace_reserve_positive {
                "reserve"
            } else {
                "ahead"
            },
            |this, v, cx| {
                let reserve = v == "reserve";
                this.update(cx, move |s| s.menu_bar_pace_reserve_positive = reserve);
            },
            cx,
        );
        let promote_supported = matches!(
            codexbar::tray::visibility::support_status(),
            codexbar::tray::visibility::TrayVisibilitySupport::Supported
        );
        let promote = dimmed(
            self.toggle(
                "menu-bar-promote-tray",
                t(K::PromoteTrayIconLabel),
                s.promote_tray_icon,
                |this, on, cx| {
                    if !matches!(
                        codexbar::tray::visibility::support_status(),
                        codexbar::tray::visibility::TrayVisibilitySupport::Supported
                    ) {
                        return;
                    }
                    // Demote only when the setting was on, so a manual pin is kept.
                    let previously_promoted = this.settings.promote_tray_icon;
                    this.update(cx, move |s| s.promote_tray_icon = on);
                    if on
                        || codexbar::tray::visibility::should_write_demotion(
                            previously_promoted,
                            on,
                        )
                    {
                        codexbar::tray::visibility::apply_promotion(on);
                    }
                },
                cx,
            ),
            !promote_supported,
        );
        let icon_fields = vec![
            Self::field_in(
                pal,
                t(K::MenuBarIconStyleLabel),
                Some(t(K::MenuBarIconStyleHelper)),
                dimmed(style, stacked),
            ),
            Self::field_in(
                pal,
                t(K::ColorPaceInTray),
                Some(t(K::ColorPaceInTrayHelper)),
                color_pace,
            ),
            Self::field_in(
                pal,
                t(K::ColorByProviderInTray),
                Some(t(K::ColorByProviderInTrayHelper)),
                color_provider,
            ),
            Self::field_in(
                pal,
                t(K::PaceSignLabel),
                Some(t(K::PaceSignHelper)),
                pace_sign,
            ),
            Self::field_in(
                pal,
                t(K::PromoteTrayIconLabel),
                Some(if promote_supported {
                    t(K::PromoteTrayIconHelper)
                } else {
                    t(K::PromoteTrayIconUnsupportedHint)
                }),
                promote,
            ),
        ];

        // Combined group (CombinedIconSectionTitle).
        let mut combined = vec![Self::field_in(
            pal,
            t(K::CombinedIconStyleLabel),
            None,
            self.select(
                "menu-bar-combined-style",
                vec![
                    ("switcher".to_string(), t(K::CombinedIconStyleSwitcher)),
                    ("stacked".to_string(), t(K::CombinedIconStyleStacked)),
                ],
                if stacked { "stacked" } else { "switcher" },
                |this, v, cx| {
                    let mode = if v == "stacked" {
                        TrayIconMode::Stacked
                    } else {
                        TrayIconMode::Single
                    };
                    this.update(cx, move |s| s.tray_icon_mode = mode);
                },
                cx,
            ),
        )];
        if stacked {
            let top = s.stacked_tray_top_provider.clone().unwrap_or_default();
            let bottom = s.stacked_tray_bottom_provider.clone().unwrap_or_default();
            let automatic = t(K::Automatic);
            combined.push(Self::field_in(
                pal,
                t(K::StackedTrayTopProvider),
                None,
                self.select(
                    "menu-bar-stacked-top",
                    stacked_options(automatic.clone(), &enabled, &bottom),
                    &top,
                    |this, v, cx| {
                        let top = non_empty(v);
                        this.update(cx, move |s| s.stacked_tray_top_provider = top);
                    },
                    cx,
                ),
            ));
            combined.push(Self::field_in(
                pal,
                t(K::StackedTrayBottomProvider),
                None,
                self.select(
                    "menu-bar-stacked-bottom",
                    stacked_options(automatic, &enabled, &top),
                    &bottom,
                    |this, v, cx| {
                        let bottom = non_empty(v);
                        this.update(cx, move |s| s.stacked_tray_bottom_provider = bottom);
                    },
                    cx,
                ),
            ));
        }
        let show_every = self.toggle(
            "menu-bar-show-every",
            t(K::ShowEveryProviderInTrayMenuLabel),
            matches!(s.tray_icon_mode, TrayIconMode::PerProvider),
            |this, on, cx| {
                if stacked_mode(this) {
                    return;
                }
                let mode = if on {
                    TrayIconMode::PerProvider
                } else {
                    TrayIconMode::Single
                };
                this.update(cx, move |s| s.tray_icon_mode = mode);
            },
            cx,
        );
        combined.push(Self::field_in(
            pal,
            t(K::ShowEveryProviderInTrayMenuLabel),
            Some(t(K::ShowEveryProviderInTrayMenuHelper)),
            dimmed(show_every, stacked),
        ));
        combined.push(Self::field_in(
            pal,
            t(K::SwitcherRowsLabel),
            None,
            self.select(
                "menu-bar-switcher-rows",
                vec![
                    ("icons".to_string(), t(K::SwitcherRowsProviderIcons)),
                    ("weekly".to_string(), t(K::SwitcherRowsWeeklyProgress)),
                ],
                if s.switcher_shows_icons {
                    "icons"
                } else {
                    "weekly"
                },
                |this, v, cx| {
                    let icons = v == "icons";
                    this.update(cx, move |s| s.switcher_shows_icons = icons);
                },
                cx,
            ),
        ));
        let highest = self.toggle(
            "menu-bar-prefer-highest",
            t(K::PreferHighestUsage),
            s.menu_bar_shows_highest_usage,
            |this, on, cx| {
                if stacked_mode(this) {
                    return;
                }
                this.update(cx, move |s| s.menu_bar_shows_highest_usage = on);
            },
            cx,
        );
        combined.push(Self::field_in(
            pal,
            t(K::PreferHighestUsage),
            Some(t(K::PreferHighestUsageHelper)),
            dimmed(highest, stacked),
        ));

        // Overview providers: the summary, then the button that opens the sheet.
        let summary = if overview_is_default(&enabled, &s.merged_overview_selected_providers) {
            t(K::OverviewProvidersDefaultSummary).replace("{}", &OVERVIEW_LIMIT.to_string())
        } else {
            selection
                .iter()
                .map(|id| provider_label(id))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let has_enabled = !enabled.is_empty();
        let configure = Self::button_in(
            pal,
            "menu-bar-overview-open",
            t(K::OverviewProvidersConfigure),
            false,
        )
        .when(has_enabled, |b| {
            b.on_press(cx.listener(|this, _, window, cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                this.menu_bar.overview_focus = Some(focus);
                this.menu_bar.overview_open = true;
                cx.notify();
            }))
        });
        combined.push(Self::field_in(
            pal,
            t(K::OverviewProvidersLabel),
            Some(SharedString::from(summary)),
            dimmed(configure.into_any_element(), !has_enabled),
        ));
        let all_accounts = self.toggle(
            "menu-bar-overview-all-accounts",
            t(K::OverviewAllAccountsLabel),
            s.merged_overview_all_accounts,
            |this, on, cx| this.update(cx, move |s| s.merged_overview_all_accounts = on),
            cx,
        );
        combined.push(Self::field_in(
            pal,
            t(K::OverviewAllAccountsLabel),
            Some(t(K::OverviewAllAccountsHelper)),
            all_accounts,
        ));

        let mut root = div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(Self::group_in(
                pal,
                Some(t(K::MenuBarIconSectionTitle)),
                icon_fields,
                None,
            ))
            .child(Self::group_in(
                pal,
                Some(t(K::CombinedIconSectionTitle)),
                combined,
                None,
            ));
        drop(covered);
        if sheet_open {
            root = root.child(self.overview_sheet(&enabled, cx));
        }
        root
    }

    /// One provider row in the overview sheet. Its own switch, because `toggle`
    /// needs a `&'static str` id and a plain fn that cannot carry the provider.
    fn overview_row(
        &self,
        id: &str,
        label: SharedString,
        on: bool,
        locked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pal = self.pal;
        let (track, knob): (gpui::Hsla, gpui::Hsla) = if on {
            (rgb(pal.accent).into(), rgb(0xffffff).into())
        } else {
            (pal.tint(0.16), rgb(pal.control).into())
        };
        let id_owned = id.to_string();
        let want = !on;
        div()
            .id(SharedString::from(format!("overview-row-{id}")))
            .role(Role::Switch)
            .aria_label(label.clone())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .py(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .when(locked, |d| d.opacity(0.45))
            .child(div().text_size(px(13.0)).child(label))
            .child(
                div()
                    .flex_none()
                    .relative()
                    .w(px(32.0))
                    .h(px(18.0))
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(track)
                    .bg(track)
                    .child(
                        div()
                            .absolute()
                            .top(px(1.0))
                            .left(px(if on { 15.0 } else { 1.0 }))
                            .size(px(14.0))
                            .rounded_full()
                            .bg(knob),
                    ),
            )
            .on_press(cx.listener(move |this, _, _, cx| {
                if locked {
                    return;
                }
                let ordered = enabled_in_order(&this.settings);
                let saved = this.settings.merged_overview_selected_providers.clone();
                let next = toggle_overview_provider(&ordered, &saved, &id_owned, want);
                this.update(cx, move |s| s.merged_overview_selected_providers = next);
            }))
            .into_any_element()
    }

    /// The "choose up to N" sheet, drawn over the pane. A click on the backdrop or OK closes it.
    fn overview_sheet(&self, enabled: &[String], cx: &mut Context<Self>) -> AnyElement {
        let pal = self.pal;
        let selection = effective_overview_selection(
            enabled,
            &self.settings.merged_overview_selected_providers,
        );
        let full = selection.len() >= OVERVIEW_LIMIT;
        let title = SharedString::from(
            self.t(K::OverviewProvidersChooseUpTo)
                .replace("{}", &OVERVIEW_LIMIT.to_string()),
        );
        let mut rows = Vec::new();
        for id in enabled {
            let on = selection.contains(id);
            let locked = !on && full;
            rows.push(self.overview_row(
                id,
                SharedString::from(provider_label(id)),
                on,
                locked,
                cx,
            ));
        }
        div()
            .id("menu-bar-overview")
            .role(Role::Button)
            .aria_label(self.t(K::ActionClose))
            .when_some(self.menu_bar.overview_focus.clone(), |b, h| {
                b.track_focus(&h)
            })
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    this.menu_bar.overview_open = false;
                    this.menu_bar.overview_focus = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(0x00000080))
            .flex()
            .items_center()
            .justify_center()
            .on_press(cx.listener(|this, _, _, cx| {
                this.menu_bar.overview_open = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("menu-bar-overview-card")
                    .w(px(420.0))
                    .bg(rgb(pal.menu_bg))
                    .border_1()
                    .border_color(pal.tint(0.12))
                    .rounded(px(10.0))
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight(650.0))
                            .child(title),
                    )
                    .children(rows)
                    .child(div().flex().justify_end().child(
                        Self::button_in(pal, "menu-bar-overview-done", "OK".into(), true).on_press(
                            cx.listener(|this, _, _, cx| {
                                this.menu_bar.overview_open = false;
                                cx.notify();
                            }),
                        ),
                    )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn eight() -> Vec<String> {
        ids(&["a", "b", "c", "d", "e", "f", "g", "h"])
    }

    #[test]
    fn empty_selection_shows_first_six_and_is_default() {
        let ordered = eight();
        assert_eq!(
            effective_overview_selection(&ordered, &[]),
            ids(&["a", "b", "c", "d", "e", "f"])
        );
        assert!(overview_is_default(&ordered, &[]));
    }

    #[test]
    fn selection_keeps_provider_order() {
        let ordered = ids(&["a", "b", "c", "d"]);
        assert_eq!(
            effective_overview_selection(&ordered, &ids(&["d", "b"])),
            ids(&["b", "d"])
        );
        assert!(!overview_is_default(&ordered, &ids(&["d"])));
    }

    #[test]
    fn unmatched_selection_falls_back_to_default() {
        let ordered = ids(&["a", "b"]);
        assert_eq!(
            effective_overview_selection(&ordered, &ids(&["z"])),
            ids(&["a", "b"])
        );
        assert!(overview_is_default(&ordered, &ids(&["z"])));
    }

    #[test]
    fn effective_selection_is_capped() {
        let ordered = eight();
        let all = eight();
        assert_eq!(
            effective_overview_selection(&ordered, &all).len(),
            OVERVIEW_LIMIT
        );
    }

    #[test]
    fn unchecking_from_default_removes_that_provider() {
        let ordered = eight();
        assert_eq!(
            toggle_overview_provider(&ordered, &[], "a", false),
            ids(&["b", "c", "d", "e", "f"])
        );
    }

    #[test]
    fn checking_adds_below_cap_and_is_ignored_when_full() {
        let ordered = eight();
        assert_eq!(
            toggle_overview_provider(&ordered, &ids(&["a"]), "c", true),
            ids(&["a", "c"])
        );
        assert_eq!(
            toggle_overview_provider(&ordered, &[], "g", true),
            ids(&["a", "b", "c", "d", "e", "f"])
        );
    }

    #[test]
    fn stacked_choices_skip_the_other_slot() {
        let enabled = ids(&["a", "b", "c"]);
        assert_eq!(stacked_choices(&enabled, "b"), ids(&["a", "c"]));
        assert_eq!(stacked_choices(&enabled, ""), ids(&["a", "b", "c"]));
    }
}
