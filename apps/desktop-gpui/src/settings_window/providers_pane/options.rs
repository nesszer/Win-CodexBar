//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/OptionsSection.tsx (282 lines),
//! with OptionalDetailsSection, AutoResumeSection, OpenAiOrganizationField, OpenAiLiveUsageSection
//! and AntigravityProfileHomesField. Ported: every switch, the claude-swap source select and the
//! Antigravity profile-home list with remove and Add (native multi-folder dialog, merged as Tauri
//! mergeProfileHomes does), the OpenAI organization text box and the claude-swap
//! executable path text box. Both text boxes save on Enter only; Tauri also saves on blur, which
//! GPUI does not do yet. Captioned, not ported: the live usage view and model-limits editor, the
//! pick-failed error line and the managed token-account gate on auto-resume.
use super::*;

/// Caption for a control that is Tauri-only or not ported yet. Never hide a control.
fn options_not_ported() -> AnyElement {
    div()
        .py(px(4.0))
        .text_size(px(12.0))
        .text_color(rgb(TEXT_2))
        .child("Not ported to GPUI yet.")
        .into_any_element()
}

impl SettingsView {
    pub(crate) fn prov_options(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let s = &self.settings;
        let mut fields: Vec<AnyElement> = Vec::new();

        // OptionalDetailsSection comes first in the group; LiteLLM and Claude only.
        if matches!(id, ProviderId::LiteLLM) {
            fields.push(self.option_row(
                K::ProviderLiteLLMModelActivity,
                K::ProviderLiteLLMModelActivityHelper,
                "optional-details-litellm",
                s.optional_details_enabled(ProviderId::LiteLLM),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_optional_details_enabled(ProviderId::LiteLLM, on);
                    });
                },
                false,
                cx,
            ));
        }
        if matches!(id, ProviderId::Claude) {
            fields.push(self.option_row(
                K::ProviderClaudeWorkspaceSpend,
                K::ProviderClaudeWorkspaceSpendHelper,
                "optional-details-claude",
                s.optional_details_enabled(ProviderId::Claude),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_optional_details_enabled(ProviderId::Claude, on);
                    });
                },
                false,
                cx,
            ));
        }

        if matches!(id, ProviderId::Codex) {
            fields.push(self.option_row(
                K::ProviderCodexLocalCostEstimates,
                K::ProviderCodexLocalCostEstimatesHelp,
                "codex-local-cost",
                s.local_session_cost_ledger_enabled(ProviderId::Codex),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_local_session_cost_ledger_enabled(ProviderId::Codex, on);
                    });
                },
                true,
                cx,
            ));
            fields.push(self.option_row(
                K::ProviderCodexOpenCodeLocalHistory,
                K::ProviderCodexOpenCodeLocalHistoryHelp,
                "codex-opencode-history",
                s.opencode_local_history_enabled(ProviderId::Codex),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_opencode_local_history_enabled(ProviderId::Codex, on);
                    });
                },
                false,
                cx,
            ));
            fields.push(self.option_row(
                K::ProviderCodexHistoricalTracking,
                K::ProviderCodexHistoryHelp,
                "codex-history",
                s.codex_historical_tracking(),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_historical_tracking(ProviderId::Codex, on);
                    });
                },
                true,
                cx,
            ));
            fields.push(self.option_row(
                K::ProviderCodexOpenAiWebExtras,
                K::ProviderCodexOpenAiWebExtrasHelp,
                "codex-web-extras",
                s.codex_openai_web_extras(),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_openai_web_extras(ProviderId::Codex, on);
                    });
                },
                false,
                cx,
            ));
            fields.push(self.option_row(
                K::ProviderCodexExternalOauth,
                K::ProviderCodexExternalOauthHelp,
                "codex-external-oauth",
                s.codex_external_oauth_sources_allowed,
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.codex_external_oauth_sources_allowed = on;
                    });
                },
                false,
                cx,
            ));
            if s.codex_openai_web_extras() {
                fields.push(self.option_row(
                    K::ProviderCodexBatterySaver,
                    K::ProviderCodexBatterySaverHelp,
                    "codex-battery-saver",
                    s.openai_web_battery_saver_enabled(ProviderId::Codex),
                    |this, on, cx| {
                        this.update(cx, |st| {
                            st.set_openai_web_battery_saver_enabled(ProviderId::Codex, on);
                        });
                    },
                    true,
                    cx,
                ));
            }
        }

        if matches!(id, ProviderId::Claude) {
            fields.push(self.option_row(
                K::ProviderClaudeAllowReadingClaudeCodeCredentials,
                K::ProviderClaudeAllowReadingClaudeCodeCredentialsHelp,
                "claude-code-credentials",
                s.claude_allow_reading_claude_code_credentials,
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.claude_allow_reading_claude_code_credentials = on;
                    });
                },
                false,
                cx,
            ));
            if s.disable_keychain_access {
                // Locked by the Advanced switch: show the value read-only, no toggle.
                let state = if s.claude_avoid_keychain_prompts() {
                    "On"
                } else {
                    "Off"
                }; // TODO locale
                fields.push(Self::field(
                    self.t(K::ProviderClaudeAvoidKeychainPrompts),
                    Some(self.t(K::ProviderClaudeAvoidKeychainPromptsHelp)),
                    div()
                        .py(px(4.0))
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_2))
                        .child(format!("{state} (locked by Disable keychain access)")) // TODO locale
                        .into_any_element(),
                ));
            } else {
                fields.push(self.option_row(
                    K::ProviderClaudeAvoidKeychainPrompts,
                    K::ProviderClaudeAvoidKeychainPromptsHelp,
                    "claude-avoid-keychain",
                    s.claude_avoid_keychain_prompts(),
                    |this, on, cx| {
                        this.update(cx, |st| {
                            st.set_claude_avoid_keychain_prompts(on);
                        });
                    },
                    false,
                    cx,
                ));
            }

            let swap_is_tcr = s.claude_swap_source().label() == "tcr";
            fields.push(self.option_row(
                K::ClaudeSwapEnable,
                if swap_is_tcr {
                    K::ClaudeTcrHint
                } else {
                    K::ClaudeSwapHint
                },
                "claude-swap",
                s.claude_swap_enabled(),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_claude_swap_enabled(on);
                    });
                },
                false,
                cx,
            ));
            if s.claude_swap_enabled() {
                let (path_label, path_help, path_placeholder) = if swap_is_tcr {
                    (
                        K::ClaudeTcrExecutablePath,
                        K::ClaudeTcrExecutablePathHelp,
                        K::ClaudeTcrExecutablePathPlaceholder,
                    )
                } else {
                    (
                        K::ClaudeSwapExecutablePath,
                        K::ClaudeSwapExecutablePathHelp,
                        K::ClaudeSwapExecutablePathPlaceholder,
                    )
                };
                let path_box = format!("claude-swap-path:{}", id.cli_name());
                let path_input = self.prov_field(
                    &path_box,
                    self.t(path_placeholder),
                    false,
                    || s.claude_swap_executable_path().to_string(),
                    |this, v, cx| {
                        this.update(cx, |st| {
                            st.set_claude_swap_executable_path(v);
                        });
                    },
                    cx,
                );
                fields.push(Self::field(
                    self.t(path_label),
                    Some(self.t(path_help)),
                    path_input.into_any_element(),
                ));
                fields.push(Self::field(
                    self.t(K::ClaudeSwapSource),
                    None,
                    self.select(
                        "claude-swap-source",
                        vec![
                            ("claude-swap".to_string(), "claude-swap".into()),
                            ("tcr".to_string(), "tcr".into()),
                        ],
                        s.claude_swap_source().label(),
                        |this, v, cx| {
                            if let Some(source) =
                                codexbar::providers::claude::claude_swap::ClaudeSwapAccountSource::parse(v)
                            {
                                this.update(cx, |st| {
                                    st.set_claude_swap_source(source);
                                });
                            }
                        },
                        cx,
                    ),
                ));
            }

            if matches!(s.claude_cookie_source(), "auto" | "browser" | "web") {
                fields.push(self.option_row(
                    K::ProviderClaudeDesktopCookies,
                    K::ProviderClaudeDesktopCookiesHelp,
                    "claude-desktop-cookies",
                    s.claude_desktop_cookies_enabled(),
                    |this, on, cx| {
                        this.update(cx, |st| {
                            st.set_claude_desktop_cookies_enabled(on);
                        });
                    },
                    false,
                    cx,
                ));
            }
        }

        if matches!(id, ProviderId::OpenAIApi) {
            let org_box = format!("openai-org:{}", id.cli_name());
            let org_input = self.prov_field(
                &org_box,
                self.t(K::OpenAiOrganizationIdPlaceholder),
                false,
                || s.organization_id(ProviderId::OpenAIApi).to_string(),
                |this, v, cx| {
                    this.update(cx, |st| {
                        st.set_organization_id(ProviderId::OpenAIApi, v);
                    });
                },
                cx,
            );
            fields.push(Self::field(
                self.t(K::OpenAiOrganizationIdLabel),
                Some(self.t(K::OpenAiOrganizationIdHelp)),
                org_input.into_any_element(),
            ));
            fields.push(self.option_row(
                K::OpenAiLiveUsageToggle,
                K::OpenAiLiveUsageToggleHelp,
                "openai-live-usage",
                s.live_usage_enabled(ProviderId::OpenAIApi),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_live_usage_enabled(ProviderId::OpenAIApi, on);
                    });
                },
                false,
                cx,
            ));
            fields.push(Self::field(
                "Live usage view and model limits editor".into(), // TODO locale
                None,
                options_not_ported(),
            ));
        }

        if matches!(id, ProviderId::Antigravity) {
            let mut list = div().flex().flex_col().gap(px(6.0));
            let homes = s.antigravity_additional_profile_homes.clone();
            if homes.is_empty() {
                list = list.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_2))
                        .child(self.t(K::AntigravityProfileHomesEmpty)),
                );
            }
            for (i, home) in homes.into_iter().enumerate() {
                let remove = home.clone();
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .text_size(px(12.0))
                                .child(SharedString::from(home)),
                        )
                        .child(
                            div()
                                .id(("antigravity-profile-home", i))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .text_size(px(12.0))
                                .text_color(rgb(TEXT_2))
                                .cursor_pointer()
                                .child(self.t(K::AntigravityProfileHomesRemove))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let gone = remove.clone();
                                    this.update(cx, |st| {
                                        st.antigravity_additional_profile_homes
                                            .retain(|p| p != &gone);
                                    });
                                })),
                        ),
                );
            }
            fields.push(Self::field(
                self.t(K::AntigravityProfileHomesLabel),
                Some(self.t(K::AntigravityProfileHomesHelp)),
                list.into_any_element(),
            ));
            let add = Self::button(
                "antigravity-add-homes",
                self.t(K::AntigravityProfileHomesAdd),
                false,
            )
            .on_click(cx.listener(|_this, _, _, cx| {
                let rx = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: None,
                });
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(paths))) = rx.await else {
                        return;
                    };
                    let picked: Vec<String> = paths
                        .iter()
                        .map(|p| p.to_string_lossy().to_string())
                        .collect();
                    this.update(cx, |this, cx| {
                        let current = this.settings.antigravity_additional_profile_homes.clone();
                        let next = merge_profile_homes(&current, &picked);
                        if next != current {
                            this.update(cx, |st| st.antigravity_additional_profile_homes = next);
                        }
                    })
                    .ok();
                })
                .detach();
            }));
            fields.push(Self::field(
                self.t(K::AntigravityProfileHomesAdd),
                None,
                add.into_any_element(),
            ));
        }

        // AutoResumeSection comes last; Codex and Claude only.
        if matches!(id, ProviderId::Codex) {
            fields.push(self.option_row(
                K::ProviderAutoResumeAfterQuotaReset,
                K::ProviderAutoResumeAfterQuotaResetHelper,
                "auto-resume-codex",
                s.auto_resume_after_quota_reset(ProviderId::Codex),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_auto_resume_after_quota_reset(ProviderId::Codex, on);
                    });
                },
                false,
                cx,
            ));
            fields.push(Self::field(
                "Managed token-account lane gate".into(), // TODO locale
                None,
                options_not_ported(),
            ));
        }
        if matches!(id, ProviderId::Claude) {
            fields.push(self.option_row(
                K::ProviderAutoResumeAfterQuotaReset,
                K::ProviderAutoResumeAfterQuotaResetHelper,
                "auto-resume-claude",
                s.auto_resume_after_quota_reset(ProviderId::Claude),
                |this, on, cx| {
                    this.update(cx, |st| {
                        st.set_auto_resume_after_quota_reset(ProviderId::Claude, on);
                    });
                },
                false,
                cx,
            ));
            fields.push(Self::field(
                "Managed token-account lane gate".into(), // TODO locale
                None,
                options_not_ported(),
            ));
        }

        Self::group(Some(self.t(K::ProviderOptionsTitle)), fields, None)
    }

    /// One switch row. `inert` marks a row that does nothing on Windows.
    fn option_row(
        &self,
        label: K,
        help: K,
        id: &'static str,
        on: bool,
        flip: Flip,
        inert: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let desc: SharedString = if inert {
            format!(
                "{} {}",
                self.t(help),
                self.t(K::ProviderOptionNotUsedOnWindows)
            )
            .into()
        } else {
            self.t(help)
        };
        Self::field(self.t(label), Some(desc), self.toggle(id, on, flip, cx))
    }
}

/// Tauri mergeProfileHomes: saved folders first, then picked ones; trimmed, blanks dropped,
/// duplicates (by profile_home_key) dropped.
fn merge_profile_homes(current: &[String], picked: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for path in current.iter().chain(picked) {
        let trimmed = path.trim();
        if trimmed.is_empty() || !seen.insert(profile_home_key(trimmed)) {
            continue;
        }
        out.push(trimmed.to_string());
    }
    out
}

/// Tauri profileHomeKey: Windows paths compare case-insensitively, either slash, no trailing slash.
fn profile_home_key(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_profile_homes_dedupes_and_keeps_order() {
        let current = vec!["C:\\A".to_string()];
        let picked = vec!["c:/a".to_string(), " C:\\B ".to_string(), "".to_string()];
        assert_eq!(
            merge_profile_homes(&current, &picked),
            vec!["C:\\A", "C:\\B"]
        );
    }
}
