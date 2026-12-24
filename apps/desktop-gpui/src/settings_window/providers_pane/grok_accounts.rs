//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/credentials/GrokAccountsSection.tsx (147 lines).
//! Ported: account list, switch, save current, remove, add login, cancel login, sign in again, per-account usage (states, bar, window, reset countdown).
//! Difference: usage is fetched one account at a time (Tauri fetches them in parallel).
use super::*;
use std::cell::RefCell;
use std::collections::HashMap;

use chrono::Utc;
use codexbar::core::ProviderError;
use codexbar::providers::grok::GrokProvider;
use codexbar::providers::grok::accounts::{
    self as grok_accounts, AccountManager, GrokAccountUsage, GrokUsageStatus,
};
use gpui::relative;

#[derive(Clone)]
struct GrokRow {
    id: String,
    email: String,
    plan: Option<String>,
    is_active: bool,
    is_saved: bool,
}

#[derive(Clone)]
enum GrokAction {
    Switch(String),
    SaveCurrent,
    Remove(String),
    Add,
    Reauthenticate(String),
}

#[derive(Clone)]
struct GrokOp {
    action: GrokAction,
    done: Option<SharedString>,
}

#[derive(Default)]
struct GrokSection {
    loaded: bool,
    rows: Vec<GrokRow>,
    /// Usage per account id. A missing entry means the usage is still loading.
    usage: HashMap<String, GrokAccountUsage>,
    busy: bool,
    logging_in: bool,
    error: Option<String>,
    message: Option<SharedString>,
}

thread_local! {
    static GROK_SECTION: RefCell<GrokSection> = RefCell::new(GrokSection::default());
}

fn grok_caption(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .text_size(px(11.0))
        .text_color(rgb(crate::theme::current().text_2))
        .child(text.into())
}

fn load_grok_rows() -> Result<Vec<GrokRow>, String> {
    let manager = AccountManager::new().map_err(|e| e.to_string())?;
    let accounts = manager.list().map_err(|e| e.to_string())?;
    Ok(accounts
        .into_iter()
        .map(|a| GrokRow {
            id: a.id,
            email: a.email,
            plan: a.plan,
            is_active: a.is_active,
            is_saved: a.is_saved,
        })
        .collect())
}

/// Fetches usage for each account, one after another (Tauri runs them in parallel).
/// Mirrors `grok_account_fetch`: retry once with a forced token refresh on AuthRequired.
fn fetch_grok_usage(rows: &[GrokRow]) -> HashMap<String, GrokAccountUsage> {
    let mut usage = HashMap::new();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(_) => {
            for row in rows {
                usage.insert(
                    row.id.clone(),
                    GrokAccountUsage::unavailable(GrokUsageStatus::Failed),
                );
            }
            return usage;
        }
    };
    for row in rows {
        let snapshot = runtime.block_on(grok_usage_for(&row.id));
        usage.insert(row.id.clone(), snapshot);
    }
    usage
}

async fn grok_usage_for(id: &str) -> GrokAccountUsage {
    let manager = match AccountManager::new() {
        Ok(manager) => manager,
        Err(_) => return GrokAccountUsage::unavailable(GrokUsageStatus::Failed),
    };
    let mut auth = manager.auth_text_for_usage(id, false).await;
    if matches!(auth, Err(ProviderError::AuthRequired)) {
        auth = manager.auth_text_for_usage(id, true).await;
    }
    let text = match auth {
        Ok(text) => text,
        Err(ProviderError::AuthRequired) => {
            return GrokAccountUsage::unavailable(GrokUsageStatus::SignInRequired);
        }
        Err(_) => return GrokAccountUsage::unavailable(GrokUsageStatus::Failed),
    };
    match GrokProvider::new().fetch_usage_from_auth_json(&text).await {
        Ok(usage) => usage,
        Err(ProviderError::AuthRequired) => {
            GrokAccountUsage::unavailable(GrokUsageStatus::SignInRequired)
        }
        Err(_) => GrokAccountUsage::unavailable(GrokUsageStatus::Failed),
    }
}

impl GrokAction {
    fn run(self, invalidate: &mut bool) -> Result<(), String> {
        match self {
            GrokAction::Switch(id) => {
                {
                    let _guard = grok_accounts::CREDENTIAL_OPERATION.blocking_lock();
                    AccountManager::new()
                        .and_then(|m| m.switch(&id))
                        .map_err(|e| e.to_string())?;
                }
                *invalidate = true;
                // Tauri selects the Orca account after the local switch. The local switch stands if this fails.
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                runtime
                    .block_on(grok_accounts::select_orca_account(&id))
                    .map_err(|e| e.to_string())
            }
            GrokAction::SaveCurrent => {
                let _guard = grok_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.save_current())
                    .map_err(|e| e.to_string())
            }
            GrokAction::Remove(id) => {
                let _guard = grok_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.remove(&id))
                    .map_err(|e| e.to_string())
            }
            GrokAction::Add => {
                // save_login takes CREDENTIAL_OPERATION itself, so don't lock here.
                grok_accounts::cleanup_abandoned_logins().map_err(|e| e.to_string())?;
                grok_accounts::begin_login();
                let login = grok_accounts::login().map_err(|e| e.to_string())?;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())?;
                runtime
                    .block_on(grok_accounts::save_login(login))
                    .map_err(|e| e.to_string())
            }
            GrokAction::Reauthenticate(id) => {
                // Tauri ignores the cleanup result here.
                let _ = grok_accounts::cleanup_abandoned_logins();
                grok_accounts::begin_login();
                let login = grok_accounts::login().map_err(|e| e.to_string())?;
                // Lock only after the browser login finishes, as Tauri does.
                let _guard = grok_accounts::CREDENTIAL_OPERATION.blocking_lock();
                AccountManager::new()
                    .and_then(|m| m.reauthenticate_with_wrote(&id, login, &mut *invalidate))
                    .map_err(|e| e.to_string())
            }
        }
    }
}

fn grok_run(cx: &mut Context<SettingsView>, op: Option<GrokOp>) {
    let started = GROK_SECTION.with(|s| {
        let mut s = s.borrow_mut();
        s.loaded = true;
        if let Some(op) = op.as_ref() {
            if s.busy {
                return false;
            }
            s.busy = true;
            s.error = None;
            s.message = None;
            if matches!(op.action, GrokAction::Add | GrokAction::Reauthenticate(_)) {
                s.logging_in = true;
            }
        }
        // Every account shows "Updating usage" until this run's results arrive.
        s.usage.clear();
        true
    });
    if !started {
        return;
    }
    let acting = op.is_some();
    let done = op.as_ref().and_then(|o| o.done.clone());
    // Switch changes the active account, so usage refreshes even when Orca selection fails.
    // Save and remove change the stored accounts, so the tray and settings update on success.
    let switched = matches!(op.as_ref().map(|o| &o.action), Some(GrokAction::Switch(_)));
    let store_changed = matches!(
        op.as_ref().map(|o| &o.action),
        Some(GrokAction::SaveCurrent | GrokAction::Remove(_))
    );
    if acting {
        cx.notify();
    }
    let task = cx.background_executor().spawn(async move {
        let mut invalidate = false;
        let result = match op {
            Some(op) => op.action.run(&mut invalidate),
            None => Ok(()),
        };
        (result, invalidate)
    });
    let bg = cx.background_executor().clone();
    cx.spawn(async move |this, cx| {
        let (result, invalidate) = task.await;
        let ok = result.is_ok();
        // On the app and before the usage loads, so the change counts at once, also
        // when Settings has closed.
        cx.update(|cx| {
            if invalidate {
                crate::account_changed(cx, ProviderId::Grok);
            } else if switched {
                crate::refresh_all(cx);
            }
            if switched || (store_changed && ok) {
                crate::tray::sync(cx);
                crate::settings_changed(cx);
            }
        });
        let (listed, usage) = bg
            .spawn(async move {
                let listed = load_grok_rows();
                let usage = match &listed {
                    Ok(rows) => fetch_grok_usage(rows),
                    Err(_) => HashMap::new(),
                };
                (listed, usage)
            })
            .await;
        GROK_SECTION.with(|s| {
            let mut s = s.borrow_mut();
            s.busy = false;
            s.logging_in = false;
            match result {
                Ok(()) => s.message = done,
                Err(e) => s.error = Some(e),
            }
            match listed {
                Ok(rows) => s.rows = rows,
                Err(e) => s.error = Some(e),
            }
            s.usage = usage;
        });
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

fn grok_ordinals(rows: &[GrokRow]) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for row in rows {
        if !map.contains_key(&row.id) {
            let next = map.len() + 1;
            map.insert(row.id.clone(), next);
        }
    }
    map
}

fn grok_name(row: &GrokRow, ordinal: Option<usize>, hide: bool, word: &str) -> String {
    if !hide {
        return row.email.clone();
    }
    match ordinal {
        Some(n) => format!("{word} {n}"),
        None => "••••".to_string(),
    }
}

/// Usage plan wins over the listed plan when it is non-empty (Tauri: `usage?.plan || account.plan`).
fn grok_meta(row: &GrokRow, usage: Option<&GrokAccountUsage>) -> String {
    usage
        .and_then(|u| u.plan.clone())
        .filter(|p| !p.is_empty())
        .or_else(|| row.plan.clone())
        .unwrap_or_default()
}

/// Whole percent used, or None when the snapshot has no usable value.
fn grok_percent(u: &GrokAccountUsage) -> Option<i64> {
    if !u.usage_available {
        return None;
    }
    let value = u.used_percent?;
    value.is_finite().then(|| value.round() as i64)
}

/// Window length as Tauri shows it: days, then hours, then minutes.
fn grok_window_label(minutes: Option<u32>) -> Option<String> {
    match minutes {
        Some(m) if m > 0 => Some(if m % 1440 == 0 {
            format!("{}d", m / 1440)
        } else if m % 60 == 0 {
            format!("{}h", m / 60)
        } else {
            format!("{m}m")
        }),
        _ => None,
    }
}

/// Time left, rounded up to whole minutes: "2h 5m" or "7m".
fn grok_countdown(seconds: i64) -> String {
    let minutes = (seconds.max(0) + 59) / 60;
    let (h, m) = (minutes / 60, minutes % 60);
    if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

impl SettingsView {
    pub(crate) fn prov_grok_accounts(&self, _id: ProviderId, cx: &mut Context<Self>) -> Div {
        let hide = self.settings.hide_personal_info;
        if !GROK_SECTION.with(|s| s.borrow().loaded) {
            grok_run(cx, None);
        }
        let (rows, busy, logging_in, error, message, usage) = GROK_SECTION.with(|s| {
            let s = s.borrow();
            (
                s.rows.clone(),
                s.busy,
                s.logging_in,
                s.error.clone(),
                s.message.clone(),
                s.usage.clone(),
            )
        });
        let word = self.t(K::Account);
        let ordinals = grok_ordinals(&rows);

        let mut fields: Vec<AnyElement> = Vec::new();
        fields.push(grok_caption(self.t(K::GrokAccountsHint)).into_any_element());
        fields.push(grok_caption(self.t(K::GrokAccountsSourceHint)).into_any_element());
        if let Some(e) = error {
            fields.push(grok_caption(e).into_any_element());
        }
        if let Some(m) = message {
            fields.push(grok_caption(m).into_any_element());
        }
        if logging_in {
            fields.push(grok_caption(self.t(K::GrokAccountsSigningIn)).into_any_element());
        }
        if rows.is_empty() {
            fields.push(grok_caption(self.t(K::GrokAccountsEmpty)).into_any_element());
        }
        for (index, row) in rows.iter().enumerate() {
            let name = grok_name(row, ordinals.get(&row.id).copied(), hide, word.trim());
            let snapshot = usage.get(&row.id);
            let meta = grok_meta(row, snapshot);
            // Scope each card's child ids; the button ids repeat across cards.
            fields.push(
                self.grok_card(cx, row, name, meta, busy, snapshot)
                    .id(("grok-card", index))
                    .into_any_element(),
            );
        }

        let mut actions = div().flex().flex_wrap().gap(px(6.0)).flex_none();
        let retry = SettingsView::button("grok-retry", self.t(K::GrokUsageRetry), false);
        let retry = if busy {
            retry.opacity(0.5).into_any_element()
        } else {
            retry
                .on_press(cx.listener(|_this, _, _, cx| grok_run(cx, None)))
                .into_any_element()
        };
        actions = actions.child(retry);
        actions = actions.child(self.grok_action(
            cx,
            "grok-add",
            self.t(K::CodexAccountsAddButton),
            true,
            !busy,
            GrokOp {
                action: GrokAction::Add,
                done: Some(self.t(K::GrokAccountsAdded)),
            },
        ));
        if logging_in {
            actions = actions.child(
                SettingsView::button(
                    "grok-cancel-login",
                    self.t(K::GrokAccountsCancelLogin),
                    false,
                )
                .on_press(cx.listener(|_this, _, _, _cx| grok_accounts::cancel_login())),
            );
        }
        fields.push(actions.into_any_element());

        SettingsView::group(Some(self.t(K::GrokAccountsTitle)), fields, None)
    }

    fn grok_card(
        &self,
        cx: &mut Context<Self>,
        row: &GrokRow,
        name: String,
        meta: String,
        busy: bool,
        usage: Option<&GrokAccountUsage>,
    ) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .py(px(10.0))
            .flex_none()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(650.0))
                    .text_color(rgb(crate::theme::current().text))
                    .child(name),
            );
        if row.is_active {
            card = card.child(grok_caption(self.t(K::TokenAccountActive)));
        }
        if !meta.is_empty() {
            card = card.child(grok_caption(meta));
        }
        card = card.child(match usage {
            Some(u) => self.grok_usage_details(u),
            None => grok_caption(self.t(K::GrokUsageLoading)),
        });

        let sign_in_required = usage.is_some_and(|u| u.status == GrokUsageStatus::SignInRequired);
        let loading = usage.is_none();
        let mut actions = div().flex().flex_wrap().gap(px(6.0)).flex_none();
        if sign_in_required {
            actions = actions.child(self.grok_action(
                cx,
                "grok-sign-in-again",
                self.t(K::GrokAccountsSignInAgain),
                true,
                !busy,
                GrokOp {
                    action: GrokAction::Reauthenticate(row.id.clone()),
                    done: Some(self.t(K::GrokAccountsReauthenticated)),
                },
            ));
        }
        if !row.is_active && row.is_saved && !sign_in_required {
            actions = actions.child(self.grok_action(
                cx,
                "grok-switch",
                self.t(K::CodexAccountsSwitchButton),
                true,
                !busy && !loading,
                GrokOp {
                    action: GrokAction::Switch(row.id.clone()),
                    done: Some(self.t(K::GrokAccountsSwitched)),
                },
            ));
        }
        if !row.is_saved {
            actions = actions.child(self.grok_action(
                cx,
                "grok-save-current",
                self.t(K::GrokAccountsSaveCurrent),
                false,
                !busy,
                GrokOp {
                    action: GrokAction::SaveCurrent,
                    done: None,
                },
            ));
        }
        if row.is_saved {
            // Tauri uses a danger style here; GPUI uses the secondary style for now.
            actions = actions.child(self.grok_action(
                cx,
                "grok-remove",
                self.t(K::CodexAccountsRemoveButton),
                false,
                !busy,
                GrokOp {
                    action: GrokAction::Remove(row.id.clone()),
                    done: None,
                },
            ));
        }
        card.child(actions)
    }

    /// Mirrors GrokAccountUsageDetails: a status line, or window and percent, a bar and the reset countdown.
    fn grok_usage_details(&self, u: &GrokAccountUsage) -> Div {
        match u.status {
            GrokUsageStatus::SignInRequired => {
                return grok_caption(self.t(K::GrokUsageSignInRequired));
            }
            GrokUsageStatus::Failed => return grok_caption(self.t(K::GrokUsageFailed)),
            GrokUsageStatus::Ready | GrokUsageStatus::Unavailable => {}
        }
        let Some(percent) = grok_percent(u) else {
            return grok_caption(self.t(K::GrokUsageUnavailable));
        };
        let mut head = Vec::new();
        if let Some(window) = grok_window_label(u.window_minutes) {
            head.push(window);
        }
        head.push(format!("{percent}% {}", self.t(K::PanelUsedSuffix)));
        let reset = match u.resets_at {
            Some(at) => format!(
                "{} {}",
                self.t(K::MetricResetsIn),
                grok_countdown((at - Utc::now()).num_seconds())
            ),
            None => self.t(K::GrokUsageResetUnavailable).to_string(),
        };
        let fill = percent.clamp(2, 100) as f32 / 100.0;
        let color = if percent >= 100 {
            crate::theme::current().error_row
        } else {
            crate::theme::current().accent
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .flex_none()
            .child(grok_caption(head.join(" · ")))
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(8.0))
                    .rounded(px(4.0))
                    .overflow_hidden()
                    .bg(white(0.1))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top_0()
                            .h_full()
                            .w(relative(fill))
                            .rounded(px(4.0))
                            .bg(rgb(color)),
                    ),
            )
            .child(grok_caption(reset))
    }

    fn grok_action(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        label: SharedString,
        primary: bool,
        enabled: bool,
        op: GrokOp,
    ) -> AnyElement {
        let button = SettingsView::button(id, label, primary);
        if enabled {
            button
                .on_press(cx.listener(move |_this, _, _, cx| grok_run(cx, Some(op.clone()))))
                .into_any_element()
        } else {
            button.opacity(0.5).into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(available: bool, pct: Option<f64>, minutes: Option<u32>) -> GrokAccountUsage {
        GrokAccountUsage {
            status: GrokUsageStatus::Ready,
            usage_available: available,
            used_percent: pct,
            plan: None,
            window_minutes: minutes,
            resets_at: None,
        }
    }

    #[test]
    fn window_label_matches_tauri() {
        assert_eq!(grok_window_label(Some(10080)), Some("7d".to_string()));
        assert_eq!(grok_window_label(Some(120)), Some("2h".to_string()));
        assert_eq!(grok_window_label(Some(90)), Some("90m".to_string()));
        assert_eq!(grok_window_label(Some(0)), None);
        assert_eq!(grok_window_label(None), None);
    }

    #[test]
    fn percent_needs_availability_and_a_finite_value() {
        assert_eq!(grok_percent(&snapshot(true, Some(42.4), None)), Some(42));
        assert_eq!(grok_percent(&snapshot(true, Some(42.6), None)), Some(43));
        assert_eq!(grok_percent(&snapshot(false, Some(42.0), None)), None);
        assert_eq!(grok_percent(&snapshot(true, None, None)), None);
        assert_eq!(grok_percent(&snapshot(true, Some(f64::NAN), None)), None);
    }

    #[test]
    fn countdown_rounds_up_to_minutes() {
        assert_eq!(grok_countdown(0), "0m");
        assert_eq!(grok_countdown(-5), "0m");
        assert_eq!(grok_countdown(61), "2m");
        assert_eq!(grok_countdown(3600), "1h 0m");
        assert_eq!(grok_countdown(3660), "1h 1m");
    }
}
