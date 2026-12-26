//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageSourceSection.tsx
//! and usageSourcePolicy.ts. Ported: the segmented option buttons (radio group), a click saves
//! the source at once when the provider offers it (the check Tauri's command makes), and the
//! selected option's description is the field help text.
//! Not ported: the busy state (the GPUI save is synchronous, so nothing is pending) and the inline
//! error (set_usage_source is infallible and SettingsView::update swallows save() errors).
//! Labels and descriptions are locale keys.
use super::*;
use crate::KeyboardFocus;
use codexbar::core::SourceMode;
use codexbar::providers::instantiate_provider;

struct UsageOption {
    value: &'static str,
    label: K,
    desc: K,
}

struct UsagePolicy {
    options: Vec<UsageOption>,
    /// Source values that hide the cookie-source section (Tauri `hideCookieSourceValues`).
    hide_cookie: &'static [&'static str],
}

fn opt(value: &'static str, label: K, desc: K) -> UsageOption {
    UsageOption { value, label, desc }
}

/// Port of usageSourcePolicy.ts. `None` means the provider has no usage-source choice.
fn usage_source_policy(id: &str) -> Option<UsagePolicy> {
    let (options, hide_cookie): (Vec<UsageOption>, &'static [&'static str]) = match id {
        "grok" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceGrokCliAutoDesc),
                opt("cli", K::UsageSourceGrokCli, K::UsageSourceGrokCliDesc),
                opt(
                    "oauth",
                    K::UsageSourceSuperGrokOAuth,
                    K::UsageSourceSuperGrokOAuthDesc,
                ),
                opt(
                    "web",
                    K::ProviderMiMoBrowserCookies,
                    K::UsageSourceGrokWebDesc,
                ),
            ],
            &[],
        ),
        "alibabatokenplan" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceBailianAutoDesc),
                opt(
                    "cli",
                    K::UsageSourceBailianCli,
                    K::UsageSourceBailianCliDesc,
                ),
                opt(
                    "web",
                    K::ProviderMiMoBrowserCookies,
                    K::UsageSourceBailianWebDesc,
                ),
            ],
            &["cli"],
        ),
        "antigravity" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceAutoAgyDesc),
                opt("cli", K::UsageSourceAgyLocal, K::UsageSourceAgyLocalDesc),
                opt(
                    "oauth",
                    K::UsageSourceGoogleOAuth,
                    K::UsageSourceGoogleOAuthDesc,
                ),
            ],
            &[],
        ),
        "nous" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceHermesAutoDesc),
                opt(
                    "oauth",
                    K::UsageSourceHermesOAuth,
                    K::UsageSourceHermesOAuthDesc,
                ),
            ],
            &[],
        ),
        "hyper" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceCharmAutoDesc),
                opt(
                    "web",
                    K::ProviderZedBrowserSession,
                    K::UsageSourceCharmWebDesc,
                ),
                opt("oauth", K::Api, K::UsageSourceCharmApiDesc),
            ],
            &[],
        ),
        "groq" => (
            vec![
                opt(
                    "auto",
                    K::UsageSourceAuto,
                    K::UsageSourceGroqWebFallbackDesc,
                ),
                opt(
                    "web",
                    K::ProviderZedBrowserSession,
                    K::UsageSourceGroqWebDesc,
                ),
                opt("oauth", K::Api, K::UsageSourcePrometheusApiDesc),
            ],
            &[],
        ),
        "zed" => (
            vec![
                opt(
                    "auto",
                    K::ProviderSourceAutoShort,
                    K::ProviderZedUsageSourceAutoHelp,
                ),
                opt(
                    "oauth",
                    K::ProviderSourceApiShort,
                    K::ProviderZedUsageSourceApiHelp,
                ),
                opt(
                    "web",
                    K::ProviderZedBrowserSession,
                    K::ProviderZedUsageSourceWebHelp,
                ),
            ],
            &[],
        ),
        "gemini" => (
            vec![
                opt(
                    "auto",
                    K::ProviderSourceAutoShort,
                    K::ProviderGeminiUsageSourceAutoHelp,
                ),
                opt(
                    "cli",
                    K::ProviderGeminiCli,
                    K::ProviderGeminiUsageSourceCliHelp,
                ),
                opt(
                    "web",
                    K::ProviderGeminiApp,
                    K::ProviderGeminiUsageSourceWebHelp,
                ),
            ],
            &["auto", "cli"],
        ),
        "gitkraken" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceGitKrakenAutoDesc),
                opt("oauth", K::Api, K::UsageSourceGitKrakenDesc),
            ],
            &[],
        ),
        "bifrost" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceBifrostAutoDesc),
                opt("oauth", K::Api, K::UsageSourceBifrostDesc),
            ],
            &[],
        ),
        "aixy" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceAixyAutoDesc),
                opt("oauth", K::Api, K::UsageSourceAixyDesc),
            ],
            &[],
        ),
        "muse" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceMuseAutoDesc),
                opt(
                    "oauth",
                    K::UsageSourceMuseCodeLogin,
                    K::UsageSourceMuseCodeDesc,
                ),
            ],
            &[],
        ),
        "venice" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceVeniceWebDesc),
                opt("oauth", K::Api, K::UsageSourceVeniceDesc),
                opt(
                    "web",
                    K::ProviderZedBrowserSession,
                    K::UsageSourceVeniceCreditsDesc,
                ),
            ],
            &[],
        ),
        "mimo" => (
            vec![
                opt(
                    "auto",
                    K::UsageSourceAuto,
                    K::ProviderMiMoUsageSourceAutoHelp,
                ),
                opt("oauth", K::Api, K::ProviderMiMoUsageSourceApiHelp),
                opt(
                    "web",
                    K::ProviderMiMoBrowserCookies,
                    K::ProviderMiMoUsageSourceWebHelp,
                ),
            ],
            &["oauth"],
        ),
        "commandcode" => (
            vec![
                opt(
                    "auto",
                    K::UsageSourceAuto,
                    K::UsageSourceCommandCodeManualDesc,
                ),
                opt("oauth", K::Api, K::UsageSourceCommandCodeApiDesc),
                opt(
                    "web",
                    K::ProviderMiMoBrowserCookies,
                    K::UsageSourceCommandCodeWebDesc,
                ),
            ],
            &["oauth"],
        ),
        "sakana" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceSakanaAutoDesc),
                opt("oauth", K::Api, K::UsageSourceSakanaApiDesc),
                opt(
                    "web",
                    K::ProviderMiMoBrowserCookies,
                    K::UsageSourceSakanaWebDesc,
                ),
            ],
            &["oauth"],
        ),
        "mistral" => (
            vec![
                opt("auto", K::UsageSourceAuto, K::UsageSourceMistralAutoDesc),
                opt("oauth", K::Api, K::UsageSourceMistralApiDesc),
                opt(
                    "web",
                    K::ProviderMiMoBrowserCookies,
                    K::UsageSourceMistralWebDesc,
                ),
            ],
            &["oauth"],
        ),
        _ => return None,
    };
    Some(UsagePolicy {
        options,
        hide_cookie,
    })
}

/// Port of shouldShowCookieSource; providers_pane.rs gates the cookie-source section with it.
pub(crate) fn should_show_cookie_source(id: &str, usage_source: Option<&str>) -> bool {
    let hidden = usage_source_policy(id)
        .is_some_and(|p| p.hide_cookie.contains(&usage_source.unwrap_or("auto")));
    !hidden
}

impl SettingsView {
    pub(crate) fn prov_usage_source(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        // Tauri returns null when the provider has no policy.
        let Some(policy) = usage_source_policy(id.cli_name()) else {
            return div().hidden();
        };
        let selected = self.settings.usage_source(id).to_string();
        let mut options: Vec<(String, SharedString)> = Vec::new();
        let mut description: Option<SharedString> = None;
        for o in policy.options {
            let label = self.t(o.label);
            if o.value == selected {
                description = Some(self.t(o.desc));
            }
            options.push((o.value.to_string(), label));
        }
        // Segmented option buttons, styled like settings_window.rs `button()`. A click saves at
        // once; set_usage_source is infallible, so there is no inline error path.
        let mut row = div().flex().flex_wrap().gap(px(6.0));
        for (i, (value, label)) in options.into_iter().enumerate() {
            let active = value == selected;
            let picked = value;
            let opt = div()
                .id(("usage-source", i))
                .focus_ring(crate::theme::current().accent)
                .role(Role::RadioButton)
                .aria_label(label.clone())
                .aria_selected(active)
                .flex_none()
                .h(px(27.0))
                .px(px(12.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.0))
                .border_1()
                .text_size(px(12.48))
                .font_weight(FontWeight(600.0))
                .whitespace_nowrap()
                .cursor_pointer()
                .child(label);
            let opt = if active {
                opt.text_color(rgb(crate::theme::current().accent))
                    .bg(gpui::rgba(0x0a84ff26))
                    .border_color(gpui::rgba(0x0a84ff4d))
            } else {
                opt.text_color(rgb(crate::theme::current().text_2))
                    .bg(white(0.06))
                    .border_color(white(0.1))
                    .hover(|s| {
                        s.bg(white(0.1))
                            .text_color(rgb(crate::theme::current().text))
                            .border_color(white(0.18))
                    })
            };
            row = row.child(opt.on_press(cx.listener(move |this, _, _, cx| {
                let Some(id) = this
                    .nav
                    .provider
                    .as_deref()
                    .and_then(ProviderId::from_cli_name)
                else {
                    return;
                };
                let value = picked.clone();
                let available = SourceMode::parse(value.trim()).is_some_and(|mode| {
                    instantiate_provider(id).available_sources().contains(&mode)
                });
                if available {
                    this.update(cx, |s| s.set_usage_source(id, value));
                }
            })));
        }
        let control = row.into_any_element();
        Self::group(
            None,
            vec![Self::field(self.t(K::UsageSource), description, control)],
            None,
        )
    }
}
