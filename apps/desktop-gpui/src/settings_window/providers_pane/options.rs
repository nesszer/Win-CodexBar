//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/OptionsSection.tsx,
//! with OptionalDetailsSection, AutoResumeSection, OpenAiOrganizationField, the OpenAI model-limits
//! editor and AntigravityProfileHomesField. Ported: every switch, the claude-swap source select, the
//! Antigravity profile-home list with remove and Add (native multi-folder dialog, merged as Tauri
//! mergeProfileHomes does; a failed pick shows an inline error), the OpenAI organization text box,
//! the OpenAI model-limits editor, the claude-swap executable path text box, and the auto-resume
//! switches (shown only while the token-account lane is unmanaged, as Tauri does). Text boxes save
//! on Enter only; Tauri also saves on blur, which GPUI does not do yet. Captioned, not ported: the
//! OpenAI live usage view.
use super::*;

use codexbar::settings::{ModelRateLimit, rate_limit_number};

/// Inline error line key under the Antigravity Add button.
const ANTIGRAVITY_HOMES_ERROR: &str = "antigravity-profile-homes";
/// Inline error line key under the OpenAI model-limits Save button.
const OPENAI_LIMITS_ERROR: &str = "openai-limits";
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
        .map(|data| data.active_account().is_none())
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
                            .text_color(rgb(TEXT_2))
                            .cursor_pointer()
                            .child(self.t(K::OpenAiLimitRemove))
                            .on_click(cx.listener(move |this, _, _, cx| {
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
            .on_click(cx.listener(|this, _, _, cx| this.save_openai_limits(cx)));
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
            fields.push(self.openai_limits_field(cx));
            fields.push(Self::field(
                "OpenAI live usage view".into(), // TODO locale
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
            .on_click(cx.listener(|this, _, _, cx| {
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
    fn merge_profile_homes_dedupes_and_keeps_order() {
        let current = vec!["C:\\A".to_string()];
        let picked = vec!["c:/a".to_string(), " C:\\B ".to_string(), "".to_string()];
        assert_eq!(
            merge_profile_homes(&current, &picked),
            vec!["C:\\A", "C:\\B"]
        );
    }
}
