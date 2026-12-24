//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageSourceSection.tsx
//! and usageSourcePolicy.ts. Ported: the segmented option buttons (radio group), a click saves
//! the source at once when the provider offers it (the check Tauri's command makes), and the
//! selected option's description is the field help text.
//! Not ported: the busy state (the GPUI save is synchronous, so nothing is pending) and the inline
//! error (set_usage_source is infallible and SettingsView::update swallows save() errors).
//! Labels and descriptions are locale keys (`Text::Key`).
use super::*;
use crate::KeyboardFocus;
use codexbar::core::SourceMode;
use codexbar::providers::instantiate_provider;

/// Label or description text: a fixed English literal or a locale key.
enum Text {
    Key(K),
}

struct UsageOption {
    value: &'static str,
    label: Text,
    desc: Text,
}

struct UsagePolicy {
    options: Vec<UsageOption>,
    /// Source values that hide the cookie-source section (Tauri `hideCookieSourceValues`).
    hide_cookie: &'static [&'static str],
}

fn opt(value: &'static str, label: Text, desc: Text) -> UsageOption {
    UsageOption { value, label, desc }
}

/// Port of usageSourcePolicy.ts. `None` means the provider has no usage-source choice.
fn usage_source_policy(id: &str) -> Option<UsagePolicy> {
    use Text::Key;
    let (options, hide_cookie): (Vec<UsageOption>, &'static [&'static str]) = match id {
        "grok" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceGrokCliAutoDesc),
                ),
                opt(
                    "cli",
                    Key(K::UsageSourceGrokCli),
                    Key(K::UsageSourceGrokCliDesc),
                ),
                opt(
                    "oauth",
                    Key(K::UsageSourceSuperGrokOAuth),
                    Key(K::UsageSourceSuperGrokOAuthDesc),
                ),
                opt(
                    "web",
                    Key(K::ProviderMiMoBrowserCookies),
                    Key(K::UsageSourceGrokWebDesc),
                ),
            ],
            &[],
        ),
        "alibabatokenplan" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceBailianAutoDesc),
                ),
                opt(
                    "cli",
                    Key(K::UsageSourceBailianCli),
                    Key(K::UsageSourceBailianCliDesc),
                ),
                opt(
                    "web",
                    Key(K::ProviderMiMoBrowserCookies),
                    Key(K::UsageSourceBailianWebDesc),
                ),
            ],
            &["cli"],
        ),
        "antigravity" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceAutoAgyDesc),
                ),
                opt(
                    "cli",
                    Key(K::UsageSourceAgyLocal),
                    Key(K::UsageSourceAgyLocalDesc),
                ),
                opt(
                    "oauth",
                    Key(K::UsageSourceGoogleOAuth),
                    Key(K::UsageSourceGoogleOAuthDesc),
                ),
            ],
            &[],
        ),
        "nous" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceHermesAutoDesc),
                ),
                opt(
                    "oauth",
                    Key(K::UsageSourceHermesOAuth),
                    Key(K::UsageSourceHermesOAuthDesc),
                ),
            ],
            &[],
        ),
        "hyper" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceCharmAutoDesc),
                ),
                opt(
                    "web",
                    Key(K::ProviderZedBrowserSession),
                    Key(K::UsageSourceCharmWebDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourceCharmApiDesc)),
            ],
            &[],
        ),
        "groq" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceGroqWebFallbackDesc),
                ),
                opt(
                    "web",
                    Key(K::ProviderZedBrowserSession),
                    Key(K::UsageSourceGroqWebDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourcePrometheusApiDesc)),
            ],
            &[],
        ),
        "zed" => (
            vec![
                opt(
                    "auto",
                    Key(K::ProviderSourceAutoShort),
                    Key(K::ProviderZedUsageSourceAutoHelp),
                ),
                opt(
                    "oauth",
                    Key(K::ProviderSourceApiShort),
                    Key(K::ProviderZedUsageSourceApiHelp),
                ),
                opt(
                    "web",
                    Key(K::ProviderZedBrowserSession),
                    Key(K::ProviderZedUsageSourceWebHelp),
                ),
            ],
            &[],
        ),
        "gemini" => (
            vec![
                opt(
                    "auto",
                    Key(K::ProviderSourceAutoShort),
                    Key(K::ProviderGeminiUsageSourceAutoHelp),
                ),
                opt(
                    "cli",
                    Key(K::ProviderGeminiCli),
                    Key(K::ProviderGeminiUsageSourceCliHelp),
                ),
                opt(
                    "web",
                    Key(K::ProviderGeminiApp),
                    Key(K::ProviderGeminiUsageSourceWebHelp),
                ),
            ],
            &["auto", "cli"],
        ),
        "gitkraken" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceGitKrakenAutoDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourceGitKrakenDesc)),
            ],
            &[],
        ),
        "bifrost" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceBifrostAutoDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourceBifrostDesc)),
            ],
            &[],
        ),
        "aixy" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceAixyAutoDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourceAixyDesc)),
            ],
            &[],
        ),
        "muse" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceMuseAutoDesc),
                ),
                opt(
                    "oauth",
                    Key(K::UsageSourceMuseCodeLogin),
                    Key(K::UsageSourceMuseCodeDesc),
                ),
            ],
            &[],
        ),
        "venice" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceVeniceWebDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourceVeniceDesc)),
                opt(
                    "web",
                    Key(K::ProviderZedBrowserSession),
                    Key(K::UsageSourceVeniceCreditsDesc),
                ),
            ],
            &[],
        ),
        "mimo" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::ProviderMiMoUsageSourceAutoHelp),
                ),
                opt("oauth", Key(K::Api), Key(K::ProviderMiMoUsageSourceApiHelp)),
                opt(
                    "web",
                    Key(K::ProviderMiMoBrowserCookies),
                    Key(K::ProviderMiMoUsageSourceWebHelp),
                ),
            ],
            &["oauth"],
        ),
        "commandcode" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceCommandCodeManualDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourceCommandCodeApiDesc)),
                opt(
                    "web",
                    Key(K::ProviderMiMoBrowserCookies),
                    Key(K::UsageSourceCommandCodeWebDesc),
                ),
            ],
            &["oauth"],
        ),
        "sakana" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceSakanaAutoDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourceSakanaApiDesc)),
                opt(
                    "web",
                    Key(K::ProviderMiMoBrowserCookies),
                    Key(K::UsageSourceSakanaWebDesc),
                ),
            ],
            &["oauth"],
        ),
        "mistral" => (
            vec![
                opt(
                    "auto",
                    Key(K::UsageSourceAuto),
                    Key(K::UsageSourceMistralAutoDesc),
                ),
                opt("oauth", Key(K::Api), Key(K::UsageSourceMistralApiDesc)),
                opt(
                    "web",
                    Key(K::ProviderMiMoBrowserCookies),
                    Key(K::UsageSourceMistralWebDesc),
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
    fn usage_text(&self, text: Text) -> SharedString {
        match text {
            Text::Key(k) => self.t(k),
        }
    }

    pub(crate) fn prov_usage_source(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        // Tauri returns null when the provider has no policy.
        let Some(policy) = usage_source_policy(id.cli_name()) else {
            return div().hidden();
        };
        let selected = self.settings.usage_source(id).to_string();
        let mut options: Vec<(String, SharedString)> = Vec::new();
        let mut description: Option<SharedString> = None;
        for o in policy.options {
            let label = self.usage_text(o.label);
            if o.value == selected {
                description = Some(self.usage_text(o.desc));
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
