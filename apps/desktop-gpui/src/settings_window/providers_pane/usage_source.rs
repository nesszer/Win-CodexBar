//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageSourceSection.tsx
//! and usageSourcePolicy.ts. The segmented radio group becomes a dropdown (select), and the
//! selected option's description is shown as the field help text.
use super::*;

/// Label or description text: a fixed English literal or a locale key.
enum Text {
    Lit(&'static str),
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
// TODO locale: literal labels and descriptions below have no locale keys yet.
fn usage_source_policy(id: &str) -> Option<UsagePolicy> {
    use Text::{Key, Lit};
    let (options, hide_cookie): (Vec<UsageOption>, &'static [&'static str]) = match id {
        "grok" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit("Tries the local Grok login first, then browser cookies."),
                ),
                opt(
                    "cli",
                    Lit("Grok CLI"),
                    Lit("Uses the locally selected Grok login principal only."),
                ),
                opt(
                    "oauth",
                    Lit("SuperGrok OAuth"),
                    Lit("Uses the local SuperGrok OAuth principal only, without browser cookies."),
                ),
                opt(
                    "web",
                    Lit("Browser cookies"),
                    Lit("Uses the configured grok.com browser session only."),
                ),
            ],
            &[],
        ),
        "alibabatokenplan" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit("Tries the signed-in Bailian CLI first, then browser cookies."),
                ),
                opt(
                    "cli",
                    Lit("Bailian CLI"),
                    Lit("Uses the locally signed-in Bailian CLI only."),
                ),
                opt(
                    "web",
                    Lit("Browser cookies"),
                    Lit("Uses the configured Model Studio / Bailian browser session only."),
                ),
            ],
            &["cli"],
        ),
        "antigravity" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit(
                        "Auto skips agy reports without account identity for selected or injected Google accounts. Try Local API / agy CLI to use the local app or agy's signed-in account, which may differ.",
                    ),
                ),
                opt(
                    "cli",
                    Lit("Local API / agy CLI"),
                    Lit(
                        "Uses the local Antigravity app or agy's signed-in account, which may differ from the selected Google account.",
                    ),
                ),
                opt(
                    "oauth",
                    Lit("Google OAuth"),
                    Lit(
                        "Reads quota from the Google API with the Antigravity OAuth credentials saved in ~/.codexbar/antigravity/oauth_creds.json.",
                    ),
                ),
            ],
            &[],
        ),
        "nous" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit("Uses the Hermes Agent login or the configured Nous token."),
                ),
                opt(
                    "oauth",
                    Lit("Hermes OAuth"),
                    Lit("Uses the read-only Nous Portal token from Hermes Agent."),
                ),
            ],
            &[],
        ),
        "hyper" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit("Tries the Charm Hyper browser session, then the configured API key."),
                ),
                opt(
                    "web",
                    Lit("Browser session"),
                    Lit("Uses the selected hyper.charm.land browser session only."),
                ),
                opt(
                    "oauth",
                    Lit("API"),
                    Lit("Uses the configured Charm Hyper API key only."),
                ),
            ],
            &[],
        ),
        "groq" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit(
                        "Tries the console.groq.com browser session, then Enterprise Prometheus metrics with the API key.",
                    ),
                ),
                opt(
                    "web",
                    Lit("Browser session"),
                    Lit("Uses the console.groq.com browser session or manual cookie header only."),
                ),
                opt(
                    "oauth",
                    Lit("API"),
                    Lit("Uses the configured API key for Enterprise Prometheus metrics only."),
                ),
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
                    Lit("Auto"),
                    Lit("Uses the configured GitKraken access token."),
                ),
                opt(
                    "oauth",
                    Lit("API"),
                    Lit("Uses the configured GitKraken access token only."),
                ),
            ],
            &[],
        ),
        "bifrost" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit("Uses the configured Bifrost gateway and virtual key."),
                ),
                opt(
                    "oauth",
                    Lit("API"),
                    Lit("Uses the configured Bifrost gateway and virtual key only."),
                ),
            ],
            &[],
        ),
        "aixy" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit("Uses the configured Aixy API key."),
                ),
                opt(
                    "oauth",
                    Lit("API"),
                    Lit("Uses the configured Aixy API key only."),
                ),
            ],
            &[],
        ),
        "muse" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit("Uses the local Muse Code device login."),
                ),
                opt(
                    "oauth",
                    Lit("Muse Code login"),
                    Lit("Uses the local Muse Code device-code login only."),
                ),
            ],
            &[],
        ),
        "venice" => (
            vec![
                opt(
                    "auto",
                    Lit("Auto"),
                    Lit(
                        "Uses the Venice API key or token account; browser sessions are used only when Web is selected.",
                    ),
                ),
                opt(
                    "oauth",
                    Lit("API"),
                    Lit("Uses the Venice API key or token account only."),
                ),
                opt(
                    "web",
                    Lit("Browser session"),
                    Lit(
                        "Reads Venice subscription credits from the selected browser session or manual cookie header.",
                    ),
                ),
            ],
            &[],
        ),
        "mimo" => (
            vec![
                opt("auto", Lit("Auto"), Key(K::ProviderMiMoUsageSourceAutoHelp)),
                opt("oauth", Lit("API"), Key(K::ProviderMiMoUsageSourceApiHelp)),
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
                    Lit("Auto"),
                    Lit(
                        "Uses the active saved session only when the cookie source is Manual; otherwise the configured Command Code API key or browser cookies.",
                    ),
                ),
                opt(
                    "oauth",
                    Lit("API"),
                    Lit(
                        "Uses the configured Command Code API key only; browser cookies are never read.",
                    ),
                ),
                opt(
                    "web",
                    Lit("Browser cookies"),
                    Lit("Uses the commandcode.ai browser session or manual cookie header only."),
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

/// Port of shouldShowCookieSource. Intended for the cookie-source section, which is not ported yet.
#[allow(dead_code)]
pub(crate) fn should_show_cookie_source(id: &str, usage_source: Option<&str>) -> bool {
    let hidden = usage_source_policy(id)
        .is_some_and(|p| p.hide_cookie.contains(&usage_source.unwrap_or("auto")));
    !hidden
}

impl SettingsView {
    fn usage_text(&self, text: Text) -> SharedString {
        match text {
            Text::Lit(s) => s.into(),
            Text::Key(k) => self.t(k),
        }
    }

    pub(crate) fn prov_usage_source(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        // Tauri returns null when the provider has no policy.
        let Some(policy) = usage_source_policy(id.cli_name()) else {
            return div();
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
        // Not ported to GPUI yet: the segmented radio buttons, the busy state and inline error text.
        // A failed save goes to stderr, as in azure_api_version.rs.
        let control = self.select(
            "usage-source",
            options,
            &selected,
            |this, v, cx| {
                let Some(id) = this
                    .nav
                    .provider
                    .as_deref()
                    .and_then(ProviderId::from_cli_name)
                else {
                    return;
                };
                let value = v.to_string();
                this.update(cx, |s| s.set_usage_source(id, value));
            },
            cx,
        );
        Self::group(
            None,
            vec![Self::field(self.t(K::UsageSource), description, control)],
            None,
        )
    }
}
