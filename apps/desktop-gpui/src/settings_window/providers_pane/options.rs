//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/OptionsSection.tsx,
//! with OptionalDetailsSection, AutoResumeSection, OpenAiOrganizationField, the OpenAI model-limits
//! editor and AntigravityProfileHomesField. Ported: every switch, the claude-swap source select, the
//! Antigravity profile-home list with remove and Add (native multi-folder dialog, merged as Tauri
//! mergeProfileHomes does; a failed pick shows an inline error), the OpenAI organization text box,
//! the OpenAI model-limits editor, the claude-swap executable path text box, and the auto-resume
//! switches (shown only while the token-account lane is unmanaged, as Tauri does). Text boxes save
//! on Enter only; Tauri also saves on blur, which GPUI does not do yet. Also ported: the OpenAI live usage view (window
//! buttons, Load, summary and per-model rows; no chart), and its organization project caps (Load,
//! per-model TPM and RPM rows, the saved-project note and the truncation note).
use super::*;

use codexbar::providers::OpenAIApiProvider;
use codexbar::providers::openaiapi::live::{
    LIVE_WINDOW_MINUTES, LiveModelFilter, LiveModelRow, LiveSummary, LiveUsageError,
};
use codexbar::providers::openaiapi::org_limits::OrgRateLimitsError;
use codexbar::settings::{ApiKeys, ModelRateLimit, rate_limit_number};

/// Inline error line key under the Antigravity Add button.
const ANTIGRAVITY_HOMES_ERROR: &str = "antigravity-profile-homes";
/// Inline error line key under the OpenAI model-limits Save button.
const OPENAI_LIMITS_ERROR: &str = "openai-limits";
/// Error line key under the OpenAI live usage Load button.
const OPENAI_LIVE_USAGE_ERROR: &str = "openai-live-usage-error";
/// Error line key under the organization project caps Load button.
const OPENAI_ORG_LIMITS_ERROR: &str = "openai-org-limits-error";
/// Largest whole number that stays exact in a JS number (2^53 - 1).
const OPENAI_LIMIT_MAX_TPM: u64 = 9_007_199_254_740_991;

/// Text-box key for one limit row. An empty model is the blank draft row.
fn limit_key(kind: &str, model: &str) -> String {
    format!("openai-limit-{kind}:{model}")
}

/// Turns the editor's (model, TPM text, RPM text) rows into limits. A blank draft row is skipped.
/// Err holds the message key of the first bad row.
fn openai_limit_rows(rows: &[(String, String, String)]) -> Result<Vec<ModelRateLimit>, K> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (model, tpm, rpm) in rows {
        let name = model.trim();
        if name.is_empty() {
            if tpm.trim().is_empty() && rpm.trim().is_empty() {
                continue;
            }
            return Err(K::OpenAiLimitErrorModel);
        }
        if name.chars().count() > 200 || name.contains('\n') {
            return Err(K::OpenAiLimitErrorLine);
        }
        if !seen.insert(name.to_string()) {
            return Err(K::OpenAiLimitErrorDuplicate);
        }
        let tokens = rate_limit_number::parse(tpm.trim())
            .filter(|v| (1..=OPENAI_LIMIT_MAX_TPM).contains(v))
            .ok_or(K::OpenAiLimitErrorTpm)?;
        let requests = match rpm.trim() {
            "" => None,
            text => Some(rate_limit_number::parse(text).ok_or(K::OpenAiLimitErrorRpm)?),
        };
        out.push(ModelRateLimit::new(name.to_string(), tokens, requests));
    }
    Ok(ModelRateLimit::validated(out))
}

/// Tauri is_auto_resume_available: the switch shows only while the lane is unmanaged (the token
/// store has no active account; a load error counts as managed). Claude also needs a local
/// identity.
fn auto_resume_available(id: ProviderId) -> bool {
    let unmanaged = codexbar::core::TokenAccountStore::new()
        .load_provider(id)
        .map(|data| {
            Settings::load()
                .selected_token_account(id, Some(&data))
                .is_none()
        })
        .unwrap_or(false);
    if !unmanaged {
        return false;
    }
    match id {
        ProviderId::Claude => codexbar::providers::claude::auto_resume_identity().is_some(),
        _ => true,
    }
}

impl SettingsView {
    /// The OpenAI model-limits editor: one row per saved limit, then a blank draft row.
    /// Enter in any box saves; Remove drops a saved row at once.
    fn openai_limits_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div().flex().flex_col().gap(px(6.0));
        for (i, row) in self
            .settings
            .model_rate_limits(ProviderId::OpenAIApi)
            .iter()
            .enumerate()
        {
            let model = row.model.clone();
            let gone = model.clone();
            let tokens = self.prov_field(
                &limit_key("tpm", &model),
                self.t(K::OpenAiLimitTpmLabel),
                false,
                || row.tokens_per_minute.to_string(),
                |this, _, cx| this.save_openai_limits(cx),
                cx,
            );
            let requests = self.prov_field(
                &limit_key("rpm", &model),
                self.t(K::OpenAiLimitRpmLabel),
                false,
                || {
                    row.requests_per_minute
                        .map(|v| v.to_string())
                        .unwrap_or_default()
                },
                |this, _, cx| this.save_openai_limits(cx),
                cx,
            );
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(160.0))
                            .text_size(px(12.0))
                            .child(SharedString::from(model)),
                    )
                    .child(div().flex_1().child(tokens.into_any_element()))
                    .child(div().flex_1().child(requests.into_any_element()))
                    .child(
                        div()
                            .id(("openai-limit-remove", i))
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(4.0))
                            .text_size(px(12.0))
                            .text_color(rgb(crate::theme::current().text_2))
                            .cursor_pointer()
                            .role(Role::Button)
                            .aria_label(self.t(K::OpenAiLimitRemove))
                            .child(self.t(K::OpenAiLimitRemove))
                            .on_press(cx.listener(move |this, _, _, cx| {
                                this.remove_openai_limit(&gone, cx);
                            })),
                    ),
            );
        }
        let draft_model = self.prov_field(
            &limit_key("model", ""),
            self.t(K::OpenAiLimitModelLabel),
            false,
            String::new,
            |this, _, cx| this.save_openai_limits(cx),
            cx,
        );
        let draft_tokens = self.prov_field(
            &limit_key("tpm", ""),
            self.t(K::OpenAiLimitTpmLabel),
            false,
            String::new,
            |this, _, cx| this.save_openai_limits(cx),
            cx,
        );
        let draft_requests = self.prov_field(
            &limit_key("rpm", ""),
            self.t(K::OpenAiLimitRpmLabel),
            false,
            String::new,
            |this, _, cx| this.save_openai_limits(cx),
            cx,
        );
        list = list.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(div().w(px(160.0)).child(draft_model.into_any_element()))
                .child(div().flex_1().child(draft_tokens.into_any_element()))
                .child(div().flex_1().child(draft_requests.into_any_element())),
        );
        let save = Self::button("openai-limits-save", self.t(K::OpenAiLimitSave), true)
            .on_press(cx.listener(|this, _, _, cx| this.save_openai_limits(cx)));
        let mut footer = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(save.into_any_element());
        if let Some(err) = self.prov_error(OPENAI_LIMITS_ERROR) {
            footer = footer.child(err);
        }
        list = list.child(footer);
        Self::field(
            self.t(K::OpenAiLimitsTitle),
            Some(self.t(K::OpenAiLimitsHelp)),
            list.into_any_element(),
        )
    }

    /// Validates every row (saved and draft) and saves them. Clears the draft on success.
    fn save_openai_limits(&mut self, cx: &mut Context<Self>) {
        let saved: Vec<String> = self
            .settings
            .model_rate_limits(ProviderId::OpenAIApi)
            .iter()
            .map(|row| row.model.clone())
            .collect();
        let mut rows: Vec<(String, String, String)> = Vec::new();
        for model in saved {
            rows.push((
                model.clone(),
                self.prov_field_text(&limit_key("tpm", &model), cx),
                self.prov_field_text(&limit_key("rpm", &model), cx),
            ));
        }
        rows.push((
            self.prov_field_text(&limit_key("model", ""), cx),
            self.prov_field_text(&limit_key("tpm", ""), cx),
            self.prov_field_text(&limit_key("rpm", ""), cx),
        ));
        match openai_limit_rows(&rows) {
            Ok(limits) => {
                self.update(cx, |st| {
                    st.set_model_rate_limits(ProviderId::OpenAIApi, limits);
                });
                self.prov_error_set(OPENAI_LIMITS_ERROR, None);
                for kind in ["model", "tpm", "rpm"] {
                    self.prov_field_clear(&limit_key(kind, ""), cx);
                }
            }
            Err(key) => {
                let msg = self.t(key).to_string();
                self.prov_error_set(OPENAI_LIMITS_ERROR, Some(msg));
            }
        }
        cx.notify();
    }

    /// Drops one saved limit and its two text boxes, then saves the rest.
    fn remove_openai_limit(&mut self, model: &str, cx: &mut Context<Self>) {
        let rest: Vec<ModelRateLimit> = self
            .settings
            .model_rate_limits(ProviderId::OpenAIApi)
            .iter()
            .filter(|row| row.model != model)
            .cloned()
            .collect();
        self.update(cx, |st| {
            st.set_model_rate_limits(ProviderId::OpenAIApi, rest);
        });
        {
            let mut inputs = self.providers.inputs.borrow_mut();
            inputs.remove(&limit_key("tpm", model));
            inputs.remove(&limit_key("rpm", model));
        }
        cx.notify();
    }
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
                    self.t(K::LowPowerModeOn)
                } else {
                    self.t(K::LowPowerModeOff)
                };
                fields.push(Self::field(
                    self.t(K::ProviderClaudeAvoidKeychainPrompts),
                    Some(self.t(K::ProviderClaudeAvoidKeychainPromptsHelp)),
                    div()
                        .py(px(4.0))
                        .text_size(px(12.0))
                        .text_color(rgb(crate::theme::current().text_2))
                        .child(format_locale(
                            self.lang(),
                            K::ProviderKeychainLockedBy,
                            &[&*state],
                        ))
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
            fields.push(self.openai_limits_field(cx));
            fields.push(self.openai_live_usage_field(cx));
        }

        if matches!(id, ProviderId::Antigravity) {
            let mut list = div().flex().flex_col().gap(px(6.0));
            let homes = s.antigravity_additional_profile_homes.clone();
            if homes.is_empty() {
                list = list.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(crate::theme::current().text_2))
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
                                .text_color(rgb(crate::theme::current().text_2))
                                .cursor_pointer()
                                .role(Role::Button)
                                .aria_label(self.t(K::AntigravityProfileHomesRemove))
                                .child(self.t(K::AntigravityProfileHomesRemove))
                                .on_press(cx.listener(move |this, _, _, cx| {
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
            .on_press(cx.listener(|this, _, _, cx| {
                this.prov_error_set(ANTIGRAVITY_HOMES_ERROR, None);
                let rx = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: true,
                    prompt: None,
                });
                cx.spawn(async move |this, cx| {
                    let picked: Result<Vec<String>, String> = match rx.await {
                        Ok(Ok(Some(paths))) => Ok(paths
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect()),
                        Ok(Ok(None)) => return,
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err(String::new()),
                    };
                    this.update(cx, |this, cx| {
                        match picked {
                            Ok(picked) => {
                                let current =
                                    this.settings.antigravity_additional_profile_homes.clone();
                                let next = merge_profile_homes(&current, &picked);
                                if next != current {
                                    this.update(cx, |st| {
                                        st.antigravity_additional_profile_homes = next
                                    });
                                }
                            }
                            Err(detail) => {
                                let msg = this.t(K::AntigravityProfileHomesPickFailed).to_string();
                                let line = if detail.is_empty() {
                                    msg
                                } else {
                                    format!("{msg} {detail}")
                                };
                                this.prov_error_set(ANTIGRAVITY_HOMES_ERROR, Some(line));
                            }
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }));
            let mut add_row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(add.into_any_element());
            if let Some(err) = self.prov_error(ANTIGRAVITY_HOMES_ERROR) {
                add_row = add_row.child(err);
            }
            fields.push(Self::field(
                self.t(K::AntigravityProfileHomesAdd),
                None,
                add_row.into_any_element(),
            ));
        }

        // AutoResumeSection comes last; Codex and Claude only, while the lane is unmanaged.
        if matches!(id, ProviderId::Codex) && auto_resume_available(ProviderId::Codex) {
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
        }
        if matches!(id, ProviderId::Claude) && auto_resume_available(ProviderId::Claude) {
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
        }

        Self::group(Some(self.t(K::ProviderOptionsTitle)), fields, None)
    }

    /// One switch row. `inert` marks a row that does nothing on Windows.
    // Each argument is one visible part of the row; a struct would only rename them.
    #[allow(clippy::too_many_arguments)]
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
        Self::field(
            self.t(label),
            Some(desc),
            self.toggle(id, self.t(label), on, flip, cx),
        )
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

/// What the OpenAI live usage view shows after one fetch.
#[derive(Debug, Clone, PartialEq)]
struct LiveResult {
    /// Project scope the fetch used (None = whole organization).
    scope: Option<String>,
    window: u32,
    summary: LiveSummary,
    rows: Vec<LiveModelRow>,
}

/// Live usage view state. Lives in a static because the settings window keeps no per-pane
/// state for it; it outlives the window, so a scope change discards the stored result.
struct LiveUsageState {
    window_minutes: u32,
    busy: bool,
    result: Option<LiveResult>,
}

static LIVE_USAGE: std::sync::Mutex<LiveUsageState> = std::sync::Mutex::new(LiveUsageState {
    window_minutes: 60,
    busy: false,
    result: None,
});

fn live_state() -> std::sync::MutexGuard<'static, LiveUsageState> {
    LIVE_USAGE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The OpenAI project id to scope usage to, or None for the whole organization.
fn live_scope(project: &str) -> Option<String> {
    let trimmed = project.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// A stored result applies only to the scope it was fetched for.
fn live_result_for_scope<'a>(
    result: Option<&'a LiveResult>,
    scope: Option<&str>,
) -> Option<&'a LiveResult> {
    result.filter(|r| r.scope.as_deref() == scope)
}

/// Messages the Tauri live usage command returns for each error.
fn live_usage_error_text(error: &LiveUsageError, lang: Language) -> String {
    match error {
        LiveUsageError::MissingCredential => {
            format_locale(lang, K::LiveUsageMissingCredential, &[])
        }
        LiveUsageError::AdminKeyRequired => format_locale(lang, K::LiveUsageAdminKey, &[]),
        LiveUsageError::RateLimited => format_locale(lang, K::LiveUsageRateLimited, &[]),
        LiveUsageError::ApiFailure(code) => {
            format_locale(lang, K::LiveUsageApiFailure, &[&code.to_string()])
        }
        LiveUsageError::ParseFailure => format_locale(lang, K::LiveUsageParseFailure, &[]),
        LiveUsageError::InvalidWindow => format_locale(lang, K::LiveUsageInvalidWindow, &[]),
        LiveUsageError::Network => format_locale(lang, K::LiveUsageNetwork, &[]),
    }
}

/// One live usage fetch, run off the UI thread. The key is read here and never shown.
fn fetch_live_summary(
    scope: Option<String>,
    window: u32,
    lang: Language,
) -> Result<LiveResult, String> {
    let key = ApiKeys::load()
        .get(ProviderId::OpenAIApi.cli_name())
        .map(str::to_string);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let fetched = rt.block_on(tokio::time::timeout(
        std::time::Duration::from_secs(30),
        OpenAIApiProvider::new().fetch_live_usage(key.as_deref(), scope.as_deref(), window),
    ));
    let usage = match fetched {
        Ok(Ok(usage)) => usage,
        Ok(Err(error)) => return Err(live_usage_error_text(&error, lang)),
        Err(_) => return Err(format_locale(lang, K::LiveUsageTimedOut, &[])),
    };
    Ok(LiveResult {
        scope,
        window,
        summary: usage.summary(LiveModelFilter::AllModels),
        rows: usage.model_rows(),
    })
}

/// Plain-text rows for a live usage result (no chart yet).
fn live_result_view(result: &LiveResult, lang: Language) -> AnyElement {
    let s = &result.summary;
    let stats = [
        (K::LiveStatLatest, s.latest_tpm.to_string()),
        (
            K::LiveStatAverage,
            format!("{:.0}", s.five_minute_average_tpm),
        ),
        (K::LiveStatPeak, s.peak_tpm.to_string()),
        (K::OpenAIChartRequests, s.requests.to_string()),
        (K::LiveStatTotal, s.total_tokens.to_string()),
        (K::OpenAIChartInputTokens, s.input_tokens.to_string()),
        (
            K::OpenAIChartCachedTokens,
            s.cached_input_tokens.to_string(),
        ),
        (K::OpenAIChartOutputTokens, s.output_tokens.to_string()),
        (K::LiveStatBatch, s.batch_tokens.to_string()),
    ];
    let mut view = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .text_size(px(12.0))
        .child(format_locale(
            lang,
            K::LiveWindowMinutes,
            &[&result.window.to_string()],
        ));
    for (label, value) in stats {
        view = view.child(
            div()
                .flex()
                .flex_row()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(200.0))
                        .text_color(rgb(crate::theme::current().text_2))
                        .child(format_locale(lang, label, &[])),
                )
                .child(value),
        );
    }
    for row in &result.rows {
        let peak = row
            .peak_tpm_percent
            .map(|p| format_locale(lang, K::LivePeakOfLimit, &[&format!("{p:.0}")]))
            .unwrap_or_default();
        view = view.child(div().pt(px(6.0)).child(format_locale(
            lang,
            K::LiveRowSummary,
            &[
                &row.name,
                &row.latest_tpm.to_string(),
                &row.peak_tpm.to_string(),
                &row.total_tokens.to_string(),
                &row.requests.to_string(),
                &peak,
            ],
        )));
    }
    view.into_any_element()
}

/// One project-cap row: a model with its per-minute token and request caps.
#[derive(Debug, Clone, PartialEq)]
struct OrgLimitRow {
    model: String,
    tokens_per_minute: u64,
    requests_per_minute: Option<u64>,
}

/// What the organization project caps view shows after one fetch.
#[derive(Debug, Clone, PartialEq, Default)]
struct OrgLimitsView {
    rows: Vec<OrgLimitRow>,
    truncated: bool,
}

/// Project caps state. Static for the same reason as `LIVE_USAGE`.
struct OrgLimitsState {
    busy: bool,
    /// A project id is saved, so the organization-wide caps are not loaded (as Tauri does).
    scoped: bool,
    result: Option<OrgLimitsView>,
}

static ORG_LIMITS: std::sync::Mutex<OrgLimitsState> = std::sync::Mutex::new(OrgLimitsState {
    busy: false,
    scoped: false,
    result: None,
});

fn org_state() -> std::sync::MutexGuard<'static, OrgLimitsState> {
    ORG_LIMITS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Messages the Tauri org-limits command returns for each error.
fn org_limits_error_text(error: &OrgRateLimitsError, lang: Language) -> String {
    match error {
        OrgRateLimitsError::MissingCredential => {
            format_locale(lang, K::OrgLimitsMissingCredential, &[])
        }
        OrgRateLimitsError::AdminKeyRequired => format_locale(lang, K::OrgLimitsAdminKey, &[]),
        OrgRateLimitsError::RateLimited => format_locale(lang, K::OrgLimitsRateLimited, &[]),
        OrgRateLimitsError::ApiFailure(code) => {
            format_locale(lang, K::OrgLimitsApiFailure, &[&code.to_string()])
        }
        OrgRateLimitsError::ParseFailure => format_locale(lang, K::OrgLimitsParseFailure, &[]),
        OrgRateLimitsError::Network => format_locale(lang, K::OrgLimitsNetwork, &[]),
    }
}

/// One project-caps fetch, run off the UI thread. The key is read here and never shown.
fn fetch_org_limits(lang: Language) -> Result<OrgLimitsView, String> {
    let key = ApiKeys::load()
        .get(ProviderId::OpenAIApi.cli_name())
        .map(str::to_string);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let fetched = rt.block_on(tokio::time::timeout(
        std::time::Duration::from_secs(30),
        OpenAIApiProvider::new().fetch_org_rate_limits(key.as_deref()),
    ));
    let limits = match fetched {
        Ok(Ok(limits)) => limits,
        Ok(Err(error)) => return Err(org_limits_error_text(&error, lang)),
        Err(_) => return Err(format_locale(lang, K::OrgLimitsTimedOut, &[])),
    };
    Ok(OrgLimitsView {
        rows: limits
            .by_model
            .iter()
            .map(|(model, limit)| OrgLimitRow {
                model: model.clone(),
                tokens_per_minute: limit.tokens_per_minute,
                requests_per_minute: limit.requests_per_minute,
            })
            .collect(),
        truncated: limits.truncated,
    })
}

/// Compact token count, as Tauri's `formatTokens` (Intl en-US compact, max 1 fraction digit):
/// 999 stays, 1234 -> "1.2K", 999950 -> "1M".
fn compact_count(n: u64) -> String {
    const UNITS: [(f64, &str); 4] = [(1e3, "K"), (1e6, "M"), (1e9, "B"), (1e12, "T")];
    if n < 1_000 {
        return n.to_string();
    }
    let value = n as f64;
    let mut idx = UNITS
        .iter()
        .rposition(|(div, _)| value >= *div)
        .unwrap_or(0);
    let mut scaled = round_tenth(value / UNITS[idx].0);
    if scaled >= 1000.0 && idx + 1 < UNITS.len() {
        idx += 1;
        scaled = round_tenth(value / UNITS[idx].0);
    }
    let text = format!("{scaled:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text}{}", UNITS[idx].1)
}

fn round_tenth(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Small grey helper line, as the Tauri helper text under the org controls.
fn small_text(text: impl IntoElement) -> AnyElement {
    div()
        .text_size(px(12.0))
        .text_color(rgb(crate::theme::current().text_2))
        .child(text)
        .into_any_element()
}

impl SettingsView {
    /// Starts one fetch for the saved project scope, unless one is already running.
    fn load_openai_live_usage(&mut self, cx: &mut Context<Self>) {
        let (window, scope) = {
            let mut st = live_state();
            if st.busy {
                return;
            }
            st.busy = true;
            (
                st.window_minutes,
                live_scope(self.settings.workspace_id(ProviderId::OpenAIApi)),
            )
        };
        self.prov_error_set(OPENAI_LIVE_USAGE_ERROR, None);
        cx.notify();
        let bg = cx.background_executor().clone();
        let lang = self.lang();
        let start = bg.spawn(async move { fetch_live_summary(scope, window, lang) });
        cx.spawn(async move |this, cx| {
            let outcome = start.await;
            this.update(cx, |this, cx| {
                live_state().busy = false;
                match outcome {
                    Ok(result) => live_state().result = Some(result),
                    Err(message) => {
                        live_state().result = None;
                        this.prov_error_set(OPENAI_LIVE_USAGE_ERROR, Some(message));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Picks the window. Ignored while a fetch runs, as Tauri disables the select then.
    fn set_openai_live_window(&mut self, minutes: u32, cx: &mut Context<Self>) {
        {
            let mut st = live_state();
            if !st.busy {
                st.window_minutes = minutes;
            }
        }
        cx.notify();
    }

    /// Starts one project-caps fetch. A saved project id skips it, as Tauri does.
    fn load_openai_org_limits(&mut self, cx: &mut Context<Self>) {
        {
            let mut st = org_state();
            if st.busy {
                return;
            }
            st.scoped = false;
        }
        self.prov_error_set(OPENAI_ORG_LIMITS_ERROR, None);
        if live_scope(self.settings.workspace_id(ProviderId::OpenAIApi)).is_some() {
            {
                let mut st = org_state();
                st.scoped = true;
                st.result = None;
            }
            cx.notify();
            return;
        }
        org_state().busy = true;
        cx.notify();
        let bg = cx.background_executor().clone();
        let lang = self.lang();
        let start = bg.spawn(async move { fetch_org_limits(lang) });
        cx.spawn(async move |this, cx| {
            let outcome = start.await;
            this.update(cx, |this, cx| {
                org_state().busy = false;
                match outcome {
                    Ok(view) => org_state().result = Some(view),
                    Err(message) => {
                        org_state().result = None;
                        this.prov_error_set(OPENAI_ORG_LIMITS_ERROR, Some(message));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The organization project caps block under the live usage view (Tauri's OpenAiLiveUsageSection).
    fn openai_org_limits_block(&self, cx: &mut Context<Self>) -> AnyElement {
        let (busy, scoped, result) = {
            let st = org_state();
            (st.busy, st.scoped, st.result.clone())
        };
        let load = Self::button("openai-org-load", self.t(K::OpenAiOrgLimitsLoad), !busy)
            .on_press(cx.listener(|this, _, _, cx| this.load_openai_org_limits(cx)));
        let mut block = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(10.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::OpenAiOrgLimitsTitle)),
            )
            .child(load.into_any_element());
        if scoped {
            block = block.child(small_text(self.t(K::OpenAiOrgLimitsScoped)));
        }
        if let Some(err) = self.prov_error(OPENAI_ORG_LIMITS_ERROR) {
            block = block.child(err);
        }
        if let Some(view) = result {
            block = block.child(self.org_limits_view(&view));
        }
        block.into_any_element()
    }

    /// Plain-text project caps rows (no table yet).
    fn org_limits_view(&self, view: &OrgLimitsView) -> AnyElement {
        if view.rows.is_empty() {
            return small_text(self.t(K::OpenAiOrgLimitsEmpty));
        }
        let mut list = div().flex().flex_col().gap(px(4.0)).text_size(px(12.0));
        for row in &view.rows {
            let mut caps = format!(
                "{}: {}",
                self.t(K::OpenAiLimitTpmLabel),
                compact_count(row.tokens_per_minute)
            );
            if let Some(rpm) = row.requests_per_minute {
                caps.push_str(&format!(
                    " · {}: {}",
                    self.t(K::OpenAiLimitRpmLabel),
                    compact_count(rpm)
                ));
            }
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(200.0))
                            .text_color(rgb(crate::theme::current().text_2))
                            .child(row.model.clone()),
                    )
                    .child(caps),
            );
        }
        if view.truncated {
            list = list.child(small_text(self.t(K::OpenAiOrgLimitsTruncated)));
        }
        list.into_any_element()
    }

    fn openai_live_usage_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let (window, busy, result) = {
            let st = live_state();
            (st.window_minutes, st.busy, st.result.clone())
        };
        let scope = live_scope(self.settings.workspace_id(ProviderId::OpenAIApi));
        let shown = live_result_for_scope(result.as_ref(), scope.as_deref());

        let mut window_row = div().flex().flex_row().items_center().gap(px(6.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text_2))
                .child(self.t(K::OpenAiLiveWindowLabel)),
        );
        for minutes in LIVE_WINDOW_MINUTES {
            let (id, label) = match minutes {
                15 => ("openai-live-window-15", K::OpenAiLiveWindow15),
                60 => ("openai-live-window-60", K::OpenAiLiveWindow60),
                _ => ("openai-live-window-360", K::OpenAiLiveWindow360),
            };
            window_row = window_row.child(
                Self::button(id, self.t(label), minutes == window)
                    .role(Role::RadioButton)
                    .aria_selected(minutes == window)
                    .on_press(
                        cx.listener(move |this, _, _, cx| this.set_openai_live_window(minutes, cx)),
                    )
                    .into_any_element(),
            );
        }

        let load_label = if busy {
            K::OpenAiLiveUsageLoading
        } else {
            K::OpenAiLiveUsageLoad
        };
        let load = Self::button("openai-live-load", self.t(load_label), true)
            .on_press(cx.listener(|this, _, _, cx| this.load_openai_live_usage(cx)));
        let mut footer = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(load.into_any_element());
        if let Some(err) = self.prov_error(OPENAI_LIVE_USAGE_ERROR) {
            footer = footer.child(err);
        }

        let mut list = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(window_row.into_any_element())
            .child(footer.into_any_element());
        if let Some(result) = shown {
            list = list.child(live_result_view(result, self.lang()));
        }
        list = list.child(self.openai_org_limits_block(cx));
        Self::field(
            self.t(K::OpenAiLiveUsageTitle),
            None,
            list.into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_count_matches_intl_compact() {
        assert_eq!(compact_count(0), "0");
        assert_eq!(compact_count(999), "999");
        assert_eq!(compact_count(1_000), "1K");
        assert_eq!(compact_count(1_234), "1.2K");
        assert_eq!(compact_count(12_345), "12.3K");
        assert_eq!(compact_count(999_950), "1M");
        assert_eq!(compact_count(1_500_000), "1.5M");
        assert_eq!(compact_count(2_000_000_000), "2B");
    }

    #[test]
    fn openai_limit_rows_validates_like_the_editor() {
        let row = |m: &str, t: &str, r: &str| (m.to_string(), t.to_string(), r.to_string());
        assert_eq!(
            openai_limit_rows(&[row(" gpt-a ", "1000", ""), row("", "", "")]).ok(),
            Some(vec![ModelRateLimit::new("gpt-a".to_string(), 1000, None)]),
        );
        assert!(openai_limit_rows(&[row("gpt-a", "0", "")]).is_err());
        assert!(openai_limit_rows(&[row("gpt-a", "1000", "x")]).is_err());
        assert!(openai_limit_rows(&[row("gpt-a", "1", ""), row("gpt-a", "2", "")]).is_err());
        assert!(openai_limit_rows(&[row("", "5", "")]).is_err());
    }

    #[test]
    fn live_usage_errors_match_the_tauri_messages() {
        assert_eq!(
            live_usage_error_text(&LiveUsageError::ApiFailure(429), Language::English),
            "OpenAI live usage API failed (HTTP 429)."
        );
        assert_eq!(
            live_usage_error_text(&LiveUsageError::RateLimited, Language::English),
            "OpenAI live usage is rate limited. Try again in a minute."
        );
        assert!(
            live_usage_error_text(&LiveUsageError::AdminKeyRequired, Language::English)
                .contains("sk-admin-")
        );
    }

    #[test]
    fn live_scope_trims_and_drops_blank() {
        assert_eq!(live_scope("  proj_1 "), Some("proj_1".to_string()));
        assert_eq!(live_scope("   "), None);
        assert_eq!(live_scope(""), None);
    }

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
