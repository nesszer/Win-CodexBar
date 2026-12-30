//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/QuickActionsSection.tsx (78 lines).
//! Ported: the usage dashboard and status page links, from the provider's static metadata.
//! Ported: Buy credits, when the provider supports credits and has a dashboard URL (Tauri's
//! provider_detail.rs uses the dashboard URL for credit providers).
//! Ported: Switch account (Tauri trigger_provider_login): Copilot runs the GitHub device sign-in,
//! Kiro runs the Kiro CLI login (120 s), every other provider opens its dashboard URL
//! (Tauri provider_dashboard_url with no cached plan label).
use super::*;
use codexbar::login::{LoginOutcome, run_kiro_login_with};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Switch-account state: busy while a CLI login runs, and the last error (Tauri setErr).
#[derive(Default)]
struct SwitchState {
    busy: bool,
    error: Option<String>,
}

thread_local! {
    static SWITCH: RefCell<SwitchState> = RefCell::new(SwitchState::default());
}

/// Tauri commands/mod.rs provider_dashboard_url, login_method = None.
fn switch_dashboard_url(id: ProviderId) -> Option<String> {
    let settings = codexbar::settings::Settings::load();
    match id {
        ProviderId::MiniMax => Some(
            codexbar::providers::MiniMaxProvider::dashboard_url_for_region(Some(
                settings.api_region(id),
            )),
        ),
        ProviderId::Kimi => Some(
            codexbar::providers::KimiRegion::from_settings(Some(settings.api_region(id)))
                .console_url()
                .to_string(),
        ),
        ProviderId::LLMMan => Some(codexbar::providers::llmman::dashboard_url(Some(
            settings.workspace_id(id),
        ))),
        _ => {
            let provider = codexbar::providers::instantiate_provider(id);
            provider
                .dashboard_url_for_region(settings.api_region(id))
                .or_else(|| {
                    provider
                        .dashboard_url_for_login_method(None)
                        .map(str::to_string)
                })
        }
    }
}

pub(super) fn region_dashboard_url(id: ProviderId, region: &str, fallback: &str) -> String {
    codexbar::providers::instantiate_provider(id)
        .dashboard_url_for_region(region)
        .unwrap_or_else(|| fallback.to_string())
}

/// Whether the login command ran, so it may have replaced the saved login even when it
/// didn't finish.
fn login_may_have_changed(outcome: &LoginOutcome) -> bool {
    !matches!(
        outcome,
        LoginOutcome::MissingBinary | LoginOutcome::LaunchFailed(_)
    )
}

/// Tauri run_cli_provider_login for Kiro, with its error strings.
fn switch_kiro_login(cx: &mut Context<SettingsView>) {
    if SWITCH.with(|s| s.borrow().busy) {
        return;
    }
    SWITCH.with(|s| {
        let mut s = s.borrow_mut();
        s.busy = true;
        s.error = None;
    });
    let name = ProviderId::Kiro.metadata().display_name;
    let task = cx.background_executor().spawn(async move {
        run_kiro_login_with(120, Arc::new(AtomicBool::new(false)), |_| {}, |_| {}).outcome
    });
    cx.spawn(async move |this, cx| {
        let outcome = task.await;
        let invalidate = login_may_have_changed(&outcome);
        let error = match outcome {
            LoginOutcome::Success => None,
            LoginOutcome::MissingBinary => Some(format!(
                "{name} CLI not found. Install it and ensure it is on your PATH."
            )),
            LoginOutcome::LaunchFailed(e) => Some(format!("Failed to launch {name} login: {e}")),
            LoginOutcome::TimedOut => Some(format!("{name} login timed out")),
            LoginOutcome::Cancelled => Some(format!("{name} login cancelled")),
            LoginOutcome::Failed { status } => {
                Some(format!("{name} login failed with exit code {status}"))
            }
        };
        SWITCH.with(|s| {
            let mut s = s.borrow_mut();
            s.busy = false;
            s.error = error;
        });
        if invalidate {
            // On the app, so the sign-in counts when Settings has closed.
            cx.update(|cx| {
                crate::account_changed(cx, ProviderId::Kiro);
                crate::tray::sync(cx);
                crate::settings_changed(cx);
            });
        }
        this.update(cx, |_, cx| cx.notify()).ok();
    })
    .detach();
}

impl SettingsView {
    pub(crate) fn prov_quick_actions(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let meta = id.metadata();
        // Antigravity with automatic usage gets the Google sign-in row even without links.
        let provider = codexbar::providers::instantiate_provider(id);
        let agy_login = provider.opens_cli_login(self.settings.usage_source(id));
        // Tauri renders nothing when the provider has no dashboard and no status page.
        if !agy_login && meta.dashboard_url.is_none() && meta.status_page_url.is_none() {
            return div().hidden();
        }
        let mut buttons: Vec<AnyElement> = Vec::new();
        let busy = SWITCH.with(|s| s.borrow().busy);
        if agy_login {
            buttons.push(
                Self::button("quick-agy-login", self.t(K::ActionLoginWithGoogle), false)
                    .on_press(cx.listener(move |_, _, _, cx| {
                        if let Err(err) = provider.launch_cli_login() {
                            SWITCH.with(|s| s.borrow_mut().error = Some(err));
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if meta.dashboard_url.is_some() {
            let label = if busy {
                self.t(K::LoginPhaseRequesting)
            } else {
                self.t(K::ActionSwitchAccount)
            };
            buttons.push(
                Self::button("quick-switch-account", label, false)
                    .on_press(cx.listener(move |_, _, _, cx| {
                        if SWITCH.with(|s| s.borrow().busy) {
                            return;
                        }
                        match id {
                            ProviderId::Copilot => super::token_accounts::tok_github_login(cx),
                            ProviderId::Kiro => switch_kiro_login(cx),
                            _ => match switch_dashboard_url(id) {
                                Some(url) => cx.open_url(&url),
                                None => SWITCH.with(|s| {
                                    s.borrow_mut().error = Some(format!(
                                        "No login flow or dashboard for {}",
                                        id.metadata().display_name
                                    ))
                                }),
                            },
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if let Some(url) = meta.dashboard_url {
            let url =
                region_dashboard_url(id, codexbar::settings::Settings::load().api_region(id), url);
            buttons.push(
                Self::button(
                    "quick-usage-dashboard",
                    self.t(K::ActionUsageDashboard),
                    false,
                )
                .on_press(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                .into_any_element(),
            );
        }
        if let Some(url) = meta.status_page_url {
            buttons.push(
                Self::button("quick-status-page", self.t(K::ActionStatusPage), false)
                    .on_press(cx.listener(move |_, _, _, cx| cx.open_url(url)))
                    .into_any_element(),
            );
        }
        if meta.supports_credits
            && let Some(url) = meta.dashboard_url
        {
            let url =
                region_dashboard_url(id, codexbar::settings::Settings::load().api_region(id), url);
            buttons.push(
                Self::button("quick-buy-credits", self.t(K::ActionBuyCredits), false)
                    .on_press(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
                    .into_any_element(),
            );
        }
        let mut body: Vec<AnyElement> = vec![
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .children(buttons)
                .into_any_element(),
        ];
        if agy_login {
            body.push(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::AntigravityLoginHint))
                    .into_any_element(),
            );
        }
        if let Some(err) = SWITCH.with(|s| s.borrow().error.clone()) {
            body.push(
                div()
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().error))
                    .child(err)
                    .into_any_element(),
            );
        }
        SettingsView::group(None, body, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_that_ran_counts_as_a_change_even_when_it_failed() {
        for (outcome, expected) in [
            (LoginOutcome::Success, true),
            (LoginOutcome::TimedOut, true),
            (LoginOutcome::Cancelled, true),
            (LoginOutcome::Failed { status: 1 }, true),
            (LoginOutcome::MissingBinary, false),
            (LoginOutcome::LaunchFailed("no".into()), false),
        ] {
            assert_eq!(login_may_have_changed(&outcome), expected, "{outcome:?}");
        }
    }

    #[test]
    fn region_dashboard_url_follows_the_stepfun_region() {
        let fallback = "https://platform.stepfun.com/plan-usage";
        assert_eq!(
            region_dashboard_url(ProviderId::StepFun, "intl", fallback),
            "https://platform.stepfun.ai/plan-usage"
        );
        assert_eq!(
            region_dashboard_url(ProviderId::StepFun, "cn", fallback),
            fallback
        );
        assert_eq!(
            region_dashboard_url(ProviderId::StepFun, "", fallback),
            fallback
        );
        assert_eq!(
            region_dashboard_url(
                ProviderId::Meshy,
                "",
                "https://www.meshy.ai/developers/keys"
            ),
            "https://www.meshy.ai/developers/keys"
        );
    }
}
