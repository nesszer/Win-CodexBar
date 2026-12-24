//! Tauri: surfaces/settings/providers/sections/credentials/ClaudeSwapAccountsSection.tsx.
//! Ported: the claude-swap / TCR account rows for the Claude provider (quota labels,
//! spend, last-known usage, the session forecast line, Switch and Re-authenticate
//! buttons). A successful switch or re-authenticate re-reads the list and refreshes
//! the tray and settings (`tray::sync`, `settings_changed`). Backend calls run on
//! the background executor. Each action opens a reconciliation generation
//! (claude_reconcile.rs, Tauri's useClaudeReconciliation) and shows "Refreshing Claude
//! usage…" until the reload after it completes the generation. Not ported: Tauri's
//! process-wide mutation locks (a busy flag stands in) and last-good provenance
//! (lib/claudeSwapProvenance.ts).

use super::*;
use crate::claude_reconcile::{self, ClaudeReconciliationState, ClaudeReconciliationStatus};
use codexbar::providers::claude::claude_swap::{
    self, ClaudeSwapAccount, ClaudeSwapAccountAction, ClaudeSwapAccountList, ClaudeSwapAccountRow,
    ClaudeSwapAccountSource, ClaudeSwapUsageStatus,
};
use std::cell::RefCell;

const JOIN: &str = " \u{b7} ";

#[derive(Clone, Copy)]
enum SwapOp {
    Switch(u32),
    Reauthenticate(u32),
}

impl SwapOp {
    fn slot(self) -> u32 {
        match self {
            Self::Switch(slot) | Self::Reauthenticate(slot) => slot,
        }
    }

    fn action(self) -> ClaudeSwapAccountAction {
        match self {
            Self::Switch(_) => ClaudeSwapAccountAction::Switch,
            Self::Reauthenticate(_) => ClaudeSwapAccountAction::Reauthenticate,
        }
    }
}

#[derive(Clone)]
struct SwapCtx {
    target: String,
    path: String,
    source: ClaudeSwapAccountSource,
    hide: bool,
}

#[derive(Default)]
struct SwapSection {
    target: String,
    busy: bool,
    accounts: Vec<ClaudeSwapAccount>,
    list_error: Option<String>,
    error: Option<String>,
    message: Option<String>,
    reconcile: ClaudeReconciliationState,
}

thread_local! {
    static SWAP_SECTION: RefCell<SwapSection> = RefCell::new(SwapSection::default());
}

struct Quota {
    show_as_used: bool,
    used: String,
    left: String,
}

impl Quota {
    fn text(&self, used_percent: f64) -> String {
        quota_text(used_percent, self.show_as_used, &self.used, &self.left)
    }
}

struct SwapLabels {
    session: String,
    weekly: String,
    spend: String,
    historical: String,
    captured: String,
    unavailable: String,
    active: String,
    disabled: String,
    switch_button: String,
    reauth_button: String,
    switched: String,
    reauthenticated: String,
    forecast_template: String,
    quota_singular: String,
    quota_plural: String,
}

#[derive(Default)]
struct UsageParts {
    five: Option<f64>,
    seven: Option<f64>,
    scoped: Vec<(String, f64)>,
    spend: Option<(f64, f64, f64, Option<String>)>,
}

impl UsageParts {
    fn windows(&self, quota: &Quota, labels: &SwapLabels) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(p) = self.five {
            out.push(format!("{} {}", labels.session, quota.text(p)));
        }
        if let Some(p) = self.seven {
            out.push(format!("{} {}", labels.weekly, quota.text(p)));
        }
        for (name, p) in &self.scoped {
            out.push(format!("{name} {}", quota.text(*p)));
        }
        if let Some((used, limit, pct, currency)) = &self.spend {
            out.push(spend_text(
                &labels.spend,
                *used,
                *limit,
                *pct,
                currency.as_deref(),
            ));
        }
        out
    }
}

struct SwapAction {
    op: SwapOp,
    label: String,
    done: String,
}

struct SwapCard {
    label: String,
    meta: Option<String>,
    forecast: Option<String>,
    historical: Option<String>,
    active: bool,
    active_label: String,
    disabled: bool,
    disabled_label: String,
    error: Option<String>,
    action: Option<SwapAction>,
}

/// Tauri `formatSessionEquivalentEstimate`: the forecast line, or None without a finite forecast.
fn forecast_text(raw: Option<f64>, template: &str, singular: &str, plural: &str) -> Option<String> {
    let (number, is_singular) = crate::model::session_estimate(raw?)?;
    let unit = if is_singular { singular } else { plural };
    Some(super::usage::fill(template, &[number, unit.to_string()]))
}

/// Quota text as Tauri's quotaPercent: used is clamped to 0..=100 and flipped in left mode.
fn quota_text(
    used_percent: f64,
    show_as_used: bool,
    used_suffix: &str,
    left_suffix: &str,
) -> String {
    let used = used_percent.round().clamp(0.0, 100.0) as i64;
    if show_as_used {
        format!("{used}% {used_suffix}")
    } else {
        format!("{}% {left_suffix}", 100 - used)
    }
}

fn spend_text(
    label: &str,
    used: f64,
    limit: f64,
    used_percent: f64,
    currency: Option<&str>,
) -> String {
    let money = |value: f64| match currency {
        Some(code) if !code.is_empty() => format!("{code} {value:.2}"),
        _ => format!("{value:.2}"),
    };
    format!(
        "{label} {} / {} ({:.0}%)",
        money(used),
        money(limit),
        used_percent.round()
    )
}

fn historical_text(
    label: &str,
    captured_label: &str,
    windows: &[String],
    captured: &str,
) -> String {
    if windows.is_empty() {
        return format!("{label} ({captured_label} {captured})");
    }
    format!(
        "{label}: {} ({captured_label} {captured})",
        windows.join(JOIN)
    )
}

fn fmt_time(time: chrono::DateTime<chrono::Utc>) -> String {
    time.with_timezone(&chrono::Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

fn source_keys(source: ClaudeSwapAccountSource) -> (K, K, K, K, K) {
    match source {
        ClaudeSwapAccountSource::ClaudeSwap => (
            K::ClaudeSwapTitle,
            K::ClaudeSwapStatusNoExecutable,
            K::ClaudeSwapStatusReady,
            K::ClaudeSwapEmpty,
            K::ClaudeSwapDisabled,
        ),
        ClaudeSwapAccountSource::Tcr => (
            K::ClaudeTcrTitle,
            K::ClaudeTcrStatusNoExecutable,
            K::ClaudeTcrStatusReady,
            K::ClaudeTcrEmpty,
            K::ClaudeTcrDisabled,
        ),
    }
}

fn load_swap_accounts(
    path: &str,
    source: ClaudeSwapAccountSource,
    hide: bool,
) -> Result<Vec<ClaudeSwapAccount>, String> {
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let list = claude_swap::read_account_list(path, source).map_err(|e| e.to_string())?;
    let mut accounts = claude_swap::project_accounts(&list, source, hide);
    claude_swap::expire_stale_usage(&mut accounts, chrono::Utc::now());
    Ok(accounts)
}

fn validation_message(
    list: &ClaudeSwapAccountList,
    account: &ClaudeSwapAccountRow,
    source: ClaudeSwapAccountSource,
    op: SwapOp,
) -> String {
    if !source.supports_switching() {
        // English, as Tauri commands/claude_accounts.rs returns it
        return format!(
            "{} picks the account for each request; CodexBar does not switch its accounts.",
            source.label()
        );
    }
    if !list.supports_account_switching {
        // English, as Tauri commands/claude_accounts.rs returns it
        return "This claude-swap adapter is read-only and does not support account switching."
            .to_string();
    }
    match op {
        // English, as Tauri commands/claude_accounts.rs returns it
        SwapOp::Switch(_) if account.is_active => {
            "That claude-swap account is already active.".to_string()
        }
        // English, as Tauri commands/claude_accounts.rs returns it
        SwapOp::Switch(_) => "That claude-swap account is not available for switching.".to_string(),
        // English, as Tauri commands/claude_accounts.rs returns it
        SwapOp::Reauthenticate(_) => {
            "That claude-swap account does not currently require re-authentication.".to_string()
        }
    }
}

/// Runs one switch or re-authentication. Ok(None) = confirmed; Ok(Some(warning)) = applied but
/// not confirmed; Err = not applied, or the switch failed part-way. `invalidate` is true once
/// the switch may have changed the login.
fn run_swap_op(
    path: &str,
    source: ClaudeSwapAccountSource,
    op: SwapOp,
    invalidate: &mut bool,
) -> Result<Option<String>, String> {
    let before = claude_swap::read_account_list(path, source).map_err(|e| e.to_string())?;
    let account = before
        .accounts
        .iter()
        .find(|row| row.number == op.slot())
        // English, as Tauri commands/claude_accounts.rs returns it
        .ok_or_else(|| "claude-swap did not report that account slot.".to_string())?;
    if claude_swap::action_for_account(&before, account, source) != Some(op.action()) {
        return Err(validation_message(&before, account, source, op));
    }
    *invalidate = true;
    let switch = claude_swap::switch_account(path, op.slot()).map_err(|e| e.to_string())?;
    if !switch.switched {
        *invalidate = false;
        return Err(switch.reason);
    }
    let after = match claude_swap::read_account_list(path, source) {
        Ok(list) => list,
        // English, as Tauri commands/claude_accounts.rs returns it
        Err(error) => {
            return Ok(Some(format!(
                "claude-swap account change was applied, but confirmation failed: {error}"
            )));
        }
    };
    let confirmed = after
        .accounts
        .iter()
        .find(|row| row.number == op.slot())
        .is_some_and(|row| match op {
            SwapOp::Switch(_) => row.is_active,
            SwapOp::Reauthenticate(_) => {
                row.is_active && row.usage_status == ClaudeSwapUsageStatus::Ok
            }
        });
    // English, as Tauri commands/claude_accounts.rs returns it
    Ok((!confirmed).then(|| {
        "claude-swap account change completed without a confirmed active account.".to_string()
    }))
}

fn apply_listed(target: &str, result: Result<Vec<ClaudeSwapAccount>, String>) {
    SWAP_SECTION.with(|s| {
        let mut s = s.borrow_mut();
        if s.target != target {
            return;
        }
        match result {
            Ok(accounts) => {
                s.accounts = accounts;
                s.list_error = None;
            }
            Err(error) => {
                s.accounts.clear();
                s.list_error = Some(error);
            }
        }
    });
}

fn swap_load(cx: &mut Context<SettingsView>, ctx: SwapCtx) {
    let target = ctx.target.clone();
    SWAP_SECTION.with(|s| {
        let mut s = s.borrow_mut();
        s.target = target.clone();
        s.accounts.clear();
        s.list_error = None;
    });
    let task = cx
        .background_executor()
        .spawn(async move { load_swap_accounts(&ctx.path, ctx.source, ctx.hide) });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        apply_listed(&target, result);
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

fn swap_run(cx: &mut Context<SettingsView>, ctx: SwapCtx, op: SwapOp, done: String) {
    if SWAP_SECTION.with(|s| s.borrow().busy) {
        return;
    }
    let token = SWAP_SECTION.with(|s| {
        let mut s = s.borrow_mut();
        s.busy = true;
        s.error = None;
        s.message = None;
        s.reconcile.begin().0
    });
    cx.notify();
    let target = ctx.target.clone();
    let task = cx.background_executor().spawn(async move {
        let mut invalidate = false;
        let outcome = match super::claude_accounts::claude_mutation_guard() {
            Ok(_mutation) => run_swap_op(&ctx.path, ctx.source, op, &mut invalidate),
            Err(error) => Err(error),
        };
        (outcome, invalidate, ctx)
    });
    let bg = cx.background_executor().clone();
    cx.spawn(async move |this, cx| {
        let (outcome, invalidate, ctx) = task.await;
        // On the app and before the list loads, so the change counts at once, also
        // when Settings has closed.
        cx.update(|cx| {
            if invalidate {
                crate::account_changed(cx, ProviderId::Claude);
                crate::tray::sync(cx);
                crate::settings_changed(cx);
            }
        });
        let listed = bg
            .spawn(async move { load_swap_accounts(&ctx.path, ctx.source, ctx.hide) })
            .await;
        SWAP_SECTION.with(|s| {
            let mut s = s.borrow_mut();
            s.busy = false;
            let step = outcome.as_ref().map(|_| ()).map_err(Clone::clone);
            let reload = listed.as_ref().map(|_| ()).map_err(Clone::clone);
            s.reconcile
                .complete(token, claude_reconcile::result_from_steps(step, reload));
            match outcome {
                Ok(None) => s.message = Some(done),
                Ok(Some(warning)) => {
                    s.message = Some(done);
                    s.error = Some(warning);
                }
                Err(error) => s.error = Some(error),
            }
        });
        apply_listed(&target, listed);
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

fn swap_line(text: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .text_size(px(size))
        .text_color(rgb(color))
        .child(text.into())
}

fn swap_card_element(
    cx: &mut Context<SettingsView>,
    index: usize,
    card: SwapCard,
    busy: bool,
    ctx: &SwapCtx,
) -> AnyElement {
    let pal = crate::theme::current();
    let mut col = div()
        .id(("claude-swap-card", index))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .py(px(6.0))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight(650.0))
                .text_color(rgb(pal.text))
                .child(SharedString::from(card.label)),
        );
    if let Some(meta) = card.meta {
        col = col.child(swap_line(meta, 12.0, pal.text_2));
    }
    if let Some(forecast) = card.forecast {
        col = col.child(swap_line(forecast, 12.0, pal.text_2));
    }
    if let Some(historical) = card.historical {
        col = col.child(swap_line(historical, 12.0, pal.text_2));
    }
    if card.active {
        col = col.child(swap_line(card.active_label, 11.0, pal.accent));
    }
    if card.disabled {
        col = col.child(swap_line(card.disabled_label, 11.0, pal.text_2));
    }
    if let Some(error) = card.error {
        col = col.child(swap_line(error, 12.0, pal.error_row));
    }
    if let Some(action) = card.action {
        let primary = matches!(action.op, SwapOp::Reauthenticate(_));
        let id = match action.op {
            SwapOp::Switch(_) => "claude-swap-switch",
            SwapOp::Reauthenticate(_) => "claude-swap-reauthenticate",
        };
        let button = SettingsView::button(id, SharedString::from(action.label), primary);
        let element = if busy {
            button.opacity(0.5).into_any_element()
        } else {
            let ctx = ctx.clone();
            let op = action.op;
            let done = action.done;
            button
                .on_press(cx.listener(move |_this, _, _, cx| {
                    swap_run(cx, ctx.clone(), op, done.clone());
                }))
                .into_any_element()
        };
        col = col.child(element);
    }
    col.into_any_element()
}

fn usage_parts_of(
    five_hour: Option<f64>,
    seven_day: Option<f64>,
    scoped: Vec<(String, f64)>,
    spend: Option<(f64, f64, f64, Option<String>)>,
) -> UsageParts {
    UsageParts {
        five: five_hour,
        seven: seven_day,
        scoped,
        spend,
    }
}

fn swap_card(a: &ClaudeSwapAccount, quota: &Quota, labels: &SwapLabels) -> SwapCard {
    let live = usage_parts_of(
        a.five_hour.as_ref().map(|w| w.used_percent),
        a.seven_day.as_ref().map(|w| w.used_percent),
        a.scoped
            .iter()
            .map(|w| (w.name.clone(), w.used_percent))
            .collect(),
        a.spend
            .as_ref()
            .map(|s| (s.used, s.limit, s.used_percent, s.currency_code.clone())),
    );
    let meta_parts = live.windows(quota, labels);
    let meta = if !meta_parts.is_empty() {
        Some(meta_parts.join(JOIN))
    } else if a.error.is_none() {
        Some(labels.unavailable.clone())
    } else {
        None
    };
    let historical = a.historical_usage.as_ref().map(|h| {
        let past = usage_parts_of(
            h.five_hour.as_ref().map(|w| w.used_percent),
            h.seven_day.as_ref().map(|w| w.used_percent),
            h.scoped
                .iter()
                .map(|w| (w.name.clone(), w.used_percent))
                .collect(),
            h.spend
                .as_ref()
                .map(|s| (s.used, s.limit, s.used_percent, s.currency_code.clone())),
        );
        historical_text(
            &labels.historical,
            &labels.captured,
            &past.windows(quota, labels),
            &fmt_time(h.fetched_at),
        )
    });
    let action = a.action.as_ref().map(|act| match act {
        ClaudeSwapAccountAction::Switch => SwapAction {
            op: SwapOp::Switch(a.slot),
            label: labels.switch_button.clone(),
            done: labels.switched.clone(),
        },
        ClaudeSwapAccountAction::Reauthenticate => SwapAction {
            op: SwapOp::Reauthenticate(a.slot),
            label: labels.reauth_button.clone(),
            done: labels.reauthenticated.clone(),
        },
    });
    let forecast = forecast_text(
        a.session_equivalent_forecast
            .as_ref()
            .map(|f| f.estimated_windows_to_exhaust_weekly),
        &labels.forecast_template,
        &labels.quota_singular,
        &labels.quota_plural,
    );
    SwapCard {
        label: a.label.clone(),
        meta,
        forecast,
        historical,
        active: a.is_active,
        active_label: labels.active.clone(),
        disabled: a.is_disabled,
        disabled_label: labels.disabled.clone(),
        error: a.error.clone(),
        action,
    }
}

impl SettingsView {
    pub(crate) fn prov_claude_swap_accounts(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        if !matches!(id, ProviderId::Claude) || !self.settings.claude_swap_enabled() {
            return div().hidden();
        }
        let source = self.settings.claude_swap_source();
        let path = self
            .settings
            .claude_swap_executable_path()
            .trim()
            .to_string();
        let hide = self.settings.hide_personal_info;
        let ctx = SwapCtx {
            target: format!("{source:?}|{path}|{hide}"),
            path: path.clone(),
            source,
            hide,
        };
        if SWAP_SECTION.with(|s| s.borrow().target != ctx.target) {
            swap_load(cx, ctx.clone());
        }
        let (reconciling, busy, accounts, list_error, error, message) = SWAP_SECTION.with(|s| {
            let s = s.borrow();
            (
                s.reconcile
                    .snapshot()
                    .is_some_and(|snap| snap.status == ClaudeReconciliationStatus::Pending),
                s.busy,
                s.accounts.clone(),
                s.list_error.clone(),
                s.error.clone(),
                s.message.clone(),
            )
        });

        let (title_key, no_exec_key, ready_key, empty_key, disabled_key) = source_keys(source);
        let quota = Quota {
            show_as_used: self.settings.show_as_used,
            used: self.t(K::PanelUsedSuffix).to_string(),
            left: self.t(K::PanelLeftSuffix).to_string(),
        };
        let labels = SwapLabels {
            session: self.t(K::ProviderSession).to_string(),
            weekly: self.t(K::ProviderWeekly).to_string(),
            spend: self.t(K::ClaudeSwapSpend).to_string(),
            historical: self.t(K::ClaudeSwapHistoricalUsage).to_string(),
            captured: self.t(K::ClaudeSwapHistoricalCapturedAt).to_string(),
            unavailable: self.t(K::ClaudeSwapUsageUnavailable).to_string(),
            active: self.t(K::TokenAccountActive).to_string(),
            disabled: self.t(disabled_key).to_string(),
            switch_button: self.t(K::ClaudeSwapSwitchButton).to_string(),
            reauth_button: self.t(K::ClaudeSwapReauthenticateButton).to_string(),
            switched: self.t(K::ClaudeSwapSwitched).to_string(),
            reauthenticated: self.t(K::ClaudeSwapReauthenticated).to_string(),
            forecast_template: self.t(K::SessionEquivalentEstimate).to_string(),
            quota_singular: self.t(K::SessionQuotaLeftSingular).to_string(),
            quota_plural: self.t(K::SessionQuotaLeftPlural).to_string(),
        };
        let title = self.t(title_key).to_string();
        let configured = !path.is_empty();
        let status = if configured {
            self.t(ready_key).to_string()
        } else {
            self.t(no_exec_key).to_string()
        };
        let empty = self.t(empty_key).to_string();
        let pal = crate::theme::current();

        let has_error = error.is_some() || list_error.is_some();
        let mut fields: Vec<AnyElement> =
            vec![swap_line(status, 12.0, pal.text_2).into_any_element()];
        if reconciling {
            let line = self.t(K::ClaudeSwapReconciling).to_string();
            fields.push(swap_line(line, 12.0, pal.text_2).into_any_element());
        }
        if let Some(message) = message {
            fields.push(swap_line(message, 12.0, pal.accent).into_any_element());
        }
        for line in [error, list_error].into_iter().flatten() {
            fields.push(swap_line(line, 12.0, pal.error_row).into_any_element());
        }
        if configured && accounts.is_empty() && !has_error {
            fields.push(swap_line(empty, 12.0, pal.text_2).into_any_element());
        }
        for (index, account) in accounts.iter().enumerate() {
            let card = swap_card(account, &quota, &labels);
            fields.push(swap_card_element(cx, index, card, busy, &ctx));
        }
        Self::group(Some(SharedString::from(title)), fields, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forecast_text_formats_estimate_and_unit() {
        let t = "Estimated: {} {}";
        let (s, p) = ("session quota left", "session quotas left");
        assert_eq!(
            forecast_text(Some(6.5), t, s, p).as_deref(),
            Some("Estimated: 6.5 session quotas left")
        );
        assert_eq!(
            forecast_text(Some(1.0), t, s, p).as_deref(),
            Some("Estimated: 1 session quota left")
        );
        assert_eq!(forecast_text(Some(f64::NAN), t, s, p), None);
        assert_eq!(forecast_text(None, t, s, p), None);
    }

    #[test]
    fn quota_text_shows_used_or_left() {
        assert_eq!(quota_text(42.4, true, "used", "left"), "42% used");
        assert_eq!(quota_text(42.4, false, "used", "left"), "58% left");
        assert_eq!(quota_text(120.0, true, "used", "left"), "100% used");
        assert_eq!(quota_text(-5.0, false, "used", "left"), "100% left");
    }

    #[test]
    fn spend_text_formats_money_with_currency() {
        assert_eq!(
            spend_text("Spend", 12.5, 50.0, 25.0, Some("USD")),
            "Spend USD 12.50 / USD 50.00 (25%)"
        );
        assert_eq!(
            spend_text("Spend", 1.0, 2.0, 50.0, None),
            "Spend 1.00 / 2.00 (50%)"
        );
    }

    #[test]
    fn historical_text_joins_windows() {
        let windows = vec![
            "Session 42% used".to_string(),
            "Weekly 10% used".to_string(),
        ];
        assert_eq!(
            historical_text("Last known", "captured", &windows, "2026-12-18 10:00"),
            "Last known: Session 42% used \u{b7} Weekly 10% used (captured 2026-12-18 10:00)"
        );
    }

    #[test]
    fn historical_text_without_windows_drops_the_colon() {
        assert_eq!(
            historical_text("Last known", "captured", &[], "2026-12-18 10:00"),
            "Last known (captured 2026-12-18 10:00)"
        );
    }
}
