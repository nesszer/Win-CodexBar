//! Providers pane: identity, quick actions, menu bar metric and provider options. Owned by piece C2.
//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/ProviderDetailPane.tsx (IdentitySection,
//! QuickActionsSection, MenuBarMetricSection, OptionsSection).
//! Gaps: usage rows, cost, connection, accent colour and quota warnings are not here yet; the Refresh
//! button and the provider list (overview) are not ported.
use chrono::{DateTime, Utc};
use codexbar::core::ProviderId;
use codexbar::locale::LocaleKey as K;
use codexbar::settings::MetricPreference;
use rune::tok::TextStyle;
use rune::{Cx, El, Tx, row, text};
use rune_kit::Kit;
use serde_json::Value;

use crate::settings::SettingsWin;
use crate::settings::ui;

#[derive(Default)]
pub struct State {}

/// This part's groups for provider `id`, in Tauri order. Empty when the provider has none.
pub fn sections(
    s: &SettingsWin,
    id: ProviderId,
    _cx: &mut Cx<SettingsWin>,
    k: &Kit,
    layer: &mut Vec<El>,
) -> Vec<El> {
    let mut out = vec![identity(s, id)];
    if let Some(actions) = quick_actions(s, id) {
        out.push(actions);
    }
    out.push(menu_bar_metric(s, id, k, layer));
    let fields = options(s, id);
    if !fields.is_empty() {
        let title = s.t(K::ProviderOptionsTitle);
        out.push(ui::group("options", Some(title.as_str()), fields, None));
    }
    out
}

/// The Providers pane with no provider picked (provider list / order).
pub fn overview(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, _k: &Kit, _layer: &mut Vec<El>) -> El {
    ui::not_ported(s, "Providers")
}

fn snapshot(s: &SettingsWin, id: ProviderId) -> Option<&Value> {
    s.providers
        .iter()
        .find(|v| v.get("providerId").and_then(Value::as_str) == Some(id.cli_name()))
}

fn snapshot_text(snap: Option<&Value>, key: &str) -> Option<String> {
    snap?
        .get(key)?
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn value_text(value: &str) -> El {
    text(value)
        .font(TextStyle::new(13.0, 400.0))
        .color(ui::pal().text_2)
        .wrap()
}

fn updated_text(s: &SettingsWin, snap: Option<&Value>) -> Option<String> {
    let at = snapshot_text(snap, "updatedAt")?;
    let at = DateTime::parse_from_rfc3339(&at).ok()?.with_timezone(&Utc);
    let minutes = (Utc::now() - at).num_minutes().max(0);
    let hours = minutes / 60;
    Some(match minutes {
        0 => s.t(K::UpdatedJustNow),
        1..=59 => {
            let n = minutes.to_string();
            s.tf(K::UpdatedMinutesAgo, &[n.as_str()])
        }
        _ if hours < 24 => {
            let n = hours.to_string();
            s.tf(K::UpdatedHoursAgo, &[n.as_str()])
        }
        _ => {
            let n = (hours / 24).to_string();
            s.tf(K::UpdatedDaysAgo, &[n.as_str()])
        }
    })
}

fn identity(s: &SettingsWin, id: ProviderId) -> El {
    let snap = snapshot(s, id);
    let enabled = s.settings.enabled_providers.contains(id.cli_name());
    let mut fields = vec![ui::field(
        "enabled",
        &s.t(K::ProviderEnabled),
        None,
        ui::toggle("enabled-toggle", enabled, flip_enabled),
    )];
    let mut push = |key: &str, label: K, value: Option<String>| {
        if let Some(v) = value {
            fields.push(ui::field(key, &s.t(label), None, value_text(&v)));
        }
    };
    push("source", K::Source, snapshot_text(snap, "sourceLabel"));
    push("updated", K::Updated, updated_text(s, snap));
    if !s.settings.hide_personal_info {
        let account =
            snapshot_text(snap, "accountEmail").or_else(|| snapshot_text(snap, "accountLabel"));
        push("account", K::Account, account);
    }
    push("plan", K::Plan, snapshot_text(snap, "planName"));
    ui::group("identity", None, fields, None)
}

fn flip_enabled(s: &mut SettingsWin, on: bool) {
    let Some(id) = s.provider else { return };
    let name = id.cli_name();
    s.update(|st| {
        if on {
            st.enabled_providers.insert(name.to_owned());
        } else {
            st.enabled_providers.remove(name);
        }
    });
}

#[derive(Clone, Copy)]
enum Link {
    Dashboard,
    Status,
}

fn open_link(s: &SettingsWin, link: Link) {
    let Some(id) = s.provider else { return };
    let meta = id.metadata();
    let url = match link {
        Link::Dashboard => meta.dashboard_url,
        Link::Status => meta.status_page_url,
    };
    if let Some(url) = url {
        open_url(url);
    }
}

#[cfg(windows)]
fn open_url(url: &str) {
    if let Err(err) = std::process::Command::new("rundll32")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn()
    {
        eprintln!("could not open {url}: {err}");
    }
}

#[cfg(not(windows))]
fn open_url(url: &str) {
    eprintln!("opening {url} is Windows-only in this build");
}

fn open_dashboard(s: &mut SettingsWin, _tx: &mut Tx) {
    open_link(s, Link::Dashboard);
}

fn open_status(s: &mut SettingsWin, _tx: &mut Tx) {
    open_link(s, Link::Status);
}

/// Buy credits opens the provider dashboard, as GPUI does.
fn open_credits(s: &mut SettingsWin, _tx: &mut Tx) {
    open_link(s, Link::Dashboard);
}

fn quick_actions(s: &SettingsWin, id: ProviderId) -> Option<El> {
    let meta = id.metadata();
    let mut buttons = Vec::new();
    if meta.dashboard_url.is_some() {
        buttons.push(ui::button(
            "open-dashboard",
            &s.t(K::ActionUsageDashboard),
            false,
            open_dashboard,
        ));
    }
    if meta.status_page_url.is_some() {
        buttons.push(ui::button(
            "open-status",
            &s.t(K::ActionStatusPage),
            false,
            open_status,
        ));
    }
    if meta.supports_credits && meta.dashboard_url.is_some() {
        buttons.push(ui::button(
            "buy-credits",
            &s.t(K::ActionBuyCredits),
            false,
            open_credits,
        ));
    }
    if buttons.is_empty() {
        return None;
    }
    let row_el = row().key("actions").gap(8.0).children(buttons);
    Some(ui::group("quick-actions", None, vec![row_el], None))
}

fn metric_label(s: &SettingsWin, metric: MetricPreference) -> String {
    match metric {
        MetricPreference::Automatic => s.t(K::Automatic),
        MetricPreference::Session => s.t(K::ProviderSessionLabel),
        MetricPreference::Weekly => s.t(K::ProviderWeeklyLabel),
        MetricPreference::Model => s.t(K::DetailWindowModelSpecific),
        MetricPreference::ExtraUsage => s.t(K::ExtraUsage),
        MetricPreference::MonthlyPlan => s.t(K::MetricMonthlyPlan),
        MetricPreference::Average => s.t(K::Average),
        MetricPreference::TokensPerMinute => s.t(K::MetricTokensPerMinute),
        other => other.display_name().to_owned(),
    }
}

fn choose_metric(s: &mut SettingsWin, key: &str) {
    let Some(id) = s.provider else { return };
    let metric = MetricPreference::from_key(key).unwrap_or_default();
    s.update(|st| st.set_provider_metric(id, metric));
}

fn menu_bar_metric(s: &SettingsWin, id: ProviderId, k: &Kit, layer: &mut Vec<El>) -> El {
    let options: Vec<(String, String)> = MetricPreference::all()
        .iter()
        .filter(|m| m.is_declared_for(id))
        .map(|m| (m.key().into_owned(), metric_label(s, m.clone())))
        .collect();
    let current = s.settings.get_provider_metric(id).key().into_owned();
    let picker = ui::select(
        k,
        layer,
        "menu-bar-metric",
        &options,
        &current,
        choose_metric,
    );
    let field = ui::field(
        "menu-bar-metric",
        &s.t(K::MenuBarMetric),
        Some(s.t(K::MenuBarMetricHelper).as_str()),
        picker,
    );
    ui::group("menu-bar-metric", None, vec![field], None)
}

macro_rules! option_flip {
    ($name:ident, $setter:ident) => {
        fn $name(s: &mut SettingsWin, on: bool) {
            let Some(id) = s.provider else { return };
            s.update(|st| st.$setter(id, on));
        }
    };
}

option_flip!(flip_local_cost, set_local_session_cost_ledger_enabled);
option_flip!(flip_opencode_history, set_opencode_local_history_enabled);
option_flip!(flip_historical, set_historical_tracking);
option_flip!(flip_web_extras, set_openai_web_extras);
option_flip!(flip_battery_saver, set_openai_web_battery_saver_enabled);
option_flip!(flip_spark, set_spark_usage_visible);
option_flip!(flip_avoid_keychain, set_avoid_keychain_prompts);

fn flip_desktop_cookies(s: &mut SettingsWin, on: bool) {
    s.update(|st| st.set_claude_desktop_cookies_enabled(on));
}

fn option_toggle(
    s: &SettingsWin,
    key: &str,
    title: K,
    help: Option<K>,
    on: bool,
    flip: fn(&mut SettingsWin, bool),
) -> El {
    let help = help.map(|h| s.t(h));
    ui::field(
        key,
        &s.t(title),
        help.as_deref(),
        ui::toggle(&format!("{key}-toggle"), on, flip),
    )
}

fn options(s: &SettingsWin, id: ProviderId) -> Vec<El> {
    let st = &s.settings;
    match id.cli_name() {
        "codex" => vec![
            option_toggle(
                s,
                "local-cost",
                K::ProviderCodexLocalCostEstimates,
                Some(K::ProviderCodexLocalCostEstimatesHelp),
                st.local_session_cost_ledger_enabled(id),
                flip_local_cost,
            ),
            option_toggle(
                s,
                "opencode-history",
                K::ProviderCodexOpenCodeLocalHistory,
                Some(K::ProviderCodexOpenCodeLocalHistoryHelp),
                st.opencode_local_history_enabled(id),
                flip_opencode_history,
            ),
            option_toggle(
                s,
                "historical",
                K::ProviderCodexHistoricalTracking,
                None,
                st.historical_tracking(id),
                flip_historical,
            ),
            option_toggle(
                s,
                "web-extras",
                K::ProviderCodexOpenAiWebExtras,
                Some(K::ProviderCodexOpenAiWebExtrasHelp),
                st.openai_web_extras(id),
                flip_web_extras,
            ),
            option_toggle(
                s,
                "battery-saver",
                K::ProviderCodexBatterySaver,
                Some(K::ProviderCodexBatterySaverHelp),
                st.openai_web_battery_saver_enabled(id),
                flip_battery_saver,
            ),
            option_toggle(
                s,
                "spark",
                K::ProviderCodexSparkUsage,
                Some(K::ProviderCodexSparkUsageHelp),
                st.spark_usage_visible(id),
                flip_spark,
            ),
        ],
        "claude" => vec![
            option_toggle(
                s,
                "avoid-keychain",
                K::ProviderClaudeAvoidKeychainPrompts,
                Some(K::ProviderClaudeAvoidKeychainPromptsHelp),
                st.avoid_keychain_prompts(id),
                flip_avoid_keychain,
            ),
            option_toggle(
                s,
                "desktop-cookies",
                K::ProviderClaudeDesktopCookies,
                Some(K::ProviderClaudeDesktopCookiesHelp),
                st.claude_desktop_cookies_enabled(),
                flip_desktop_cookies,
            ),
        ],
        _ => Vec::new(),
    }
}
