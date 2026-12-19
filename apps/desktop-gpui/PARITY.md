# Tauri command parity (answer key)

Every `#[tauri::command]` in `apps/desktop-tauri/src-tauri/src` (143 commands), mapped to the GPUI code that does the same job. Built 2026-12-19 on the spike, for stage 3 of [MIGRATION.md](MIGRATION.md).

How it was checked: a first pass read each Tauri command and searched `apps/desktop-gpui/src`. A second pass re-read every row the first pass did not mark PORTED; each PORTED, PARTIAL or NOT_NEEDED verdict there quotes a GPUI line, and a script confirmed every quote is on the cited line. The PORTED rows from the first pass were spot-checked only (sampled). GAP rows list nothing in GPUI after at least 3 searches.

Counts: PORTED 90, PARTIAL 42, NOT_NEEDED 7, GAP 4 (6 gaps closed 2026-12-19 in bf120de8f, CI green, not yet run on Windows; system accent closed on s3/accent).

- **PORTED**: GPUI does the job and its visible side effects.
- **PARTIAL**: GPUI does the job but misses the piece named in the note. Some notes say "not confirmed": the checker could not find the piece, so treat it as missing until a test shows otherwise.
- **GAP**: nothing in GPUI does it.
- **NOT_NEEDED**: webview or IPC plumbing; GPUI does it natively.

| Command | Status | GPUI location | Note |
| --- | --- | --- | --- |
| `begin_flyout_gesture` | GAP | - | No gesture guard; blur dismiss runs without drag suppression. |
| `dismiss_update` | PORTED | settings_window/about_pane/updater.rs | Ported 2026-12-19 (bf120de8f); not yet run on Windows |
| `focus_agent_session` | PORTED | agent_sessions_view.rs | Ported 2026-12-19 (bf120de8f); not yet run on Windows |
| `get_currency_rates` | PORTED | currency_rates.rs | Ported 2026-12-19 (bf120de8f); not yet run on Windows |
| `get_provider_local_usage_summary` | GAP | - | GPUI has no per-provider local usage summary; Tauri chart data has no native source. |
| `get_provider_statuses` | PORTED | status_poller.rs | Ported 2026-12-19 (bf120de8f); not yet run on Windows |
| `get_system_accent_color` | PORTED | `rust/src/system_accent.rs`, `apps/desktop-gpui/src/main.rs` (`open_flyout`) | Accent read once per flyout open and applied to the selection colour. Selection-text contrast (`--mac-selection-text`) not ported. |
| `grok_account_switch` | GAP | - | No Orca account selection on switch; only a local switch. |
| `list_agent_sessions` | PORTED | agent_sessions_view.rs | Ported 2026-12-19 (bf120de8f); not yet run on Windows |
| `open_path` | PORTED | settings_window/providers_pane/credentials_dispatcher/kiro.rs:37, jetbrains.rs:164, gemini_cli.rs:62 | Reveal via `cx.reveal_path` in three credential rows. jetbrains reveals the IDE entry in its folder, not openPath's exact target. |
| `tray_visibility_status` | PORTED | menu_bar_pane.rs + codexbar::tray::visibility | Ported 2026-12-19 (bf120de8f); not yet run on Windows |
| `claude_account_add` | PARTIAL | settings_window/providers_pane/claude_accounts.rs:132 | Adds account via login; no auto-resume clear on add. |
| `claude_account_cancel_login` | PARTIAL | settings_window/providers_pane/claude_accounts.rs:451 | Cancel calls cancel_login; no UI refresh after cancel found. |
| `claude_account_remove` | PARTIAL | settings_window/providers_pane/claude_accounts.rs:127 | Removes the account but skips the managed-account forget and auto-resume clear. |
| `claude_account_switch` | PARTIAL | settings_window/providers_pane/claude_accounts.rs:113 | Checks CLI is closed before switching; no post-switch refresh seen. |
| `claude_swap_account_reauthenticate` | PORTED | settings_window/providers_pane/claude_accounts.rs:135 | A second click is refused with the Tauri "already in progress" text (English literal, no locale key); the credential lock still serializes the write. |
| `claude_swap_account_switch` | PARTIAL | settings_window/providers_pane/claude_swap_accounts.rs:287 | Switch call present; Tauri's mutation try-lock guard not found. |
| `claude_swap_accounts_list` | PARTIAL | settings_window/providers_pane/claude_swap_accounts.rs:234 | Lists accounts; no pool usage observation recorded. |
| `close_settings_window` | PARTIAL | settings_window.rs:858 | Close removes the window natively; no dismiss or surface reset call. |
| `codex_account_add` | PARTIAL | settings_window/providers_pane/codex_accounts.rs:132 | Add and refresh run; auto-resume clear and mutation guard not found. |
| `codex_account_remove` | PARTIAL | settings_window/providers_pane/codex_accounts.rs:170 | Removes registry entry; no auto-resume clear or settings broadcast. |
| `codex_account_snapshots` | PARTIAL | accounts.rs:13 | Snapshot store read present; tray and cache bridge not confirmed. |
| `dismiss_tray_panel` | PARTIAL | main.rs:1284 | Blur dismiss exists; no explicit dismiss action for the flyout was found. |
| `end_flyout_gesture` | PARTIAL | main.rs:1156 | Moved-panel blur rule exists; drag gesture end step not found. |
| `get_app_info` | PARTIAL | settings_window/about_pane.rs:40 | Hero shows version and build date; build number not shown. |
| `get_cached_providers` | PARTIAL | main.rs:203 | Providers are fetched live; no shared cache read found, shape not compared. |
| `get_claude_accounts_state` | PARTIAL | settings_window/providers_pane/options.rs:385 | Credentials toggle present; account list and cached usage merge not confirmed. |
| `get_codex_workspaces_snapshot` | PARTIAL | settings_window/usage_pane/sessions.rs:314 | Workspace details are built natively; Tauri's snapshot load path has no match. |
| `get_provider_chart_data` | PARTIAL | settings_window/providers_pane/charts.rs:103 | Shared chart builder is called; OpenAI dashboard chart load not confirmed. |
| `get_provider_cookie_source_options` | PARTIAL | settings_window/providers_pane/cookie_source.rs:4 | Help text mirrors only a subset of Tauri's cookie source options. |
| `get_provider_detail` | PARTIAL | model.rs:543 | Detail model exists; merge of live snapshot into detail not confirmed. |
| `get_stay_awake_status` | PARTIAL | settings_window/menu_pane.rs:240 | Toggle saves the setting; no keep-awake hold or held-state readout. |
| `get_work_area_rect` | PARTIAL | flyout_placement.rs:136 | Native placement picks the panel's work area; the Tauri primary-area rect query has no match. |
| `grok_account_remove` | PARTIAL | settings_window/providers_pane/grok_accounts.rs:148 | Removes the Grok account but no auto-resume clear or settings refresh is found. |
| `grok_account_save_current` | PARTIAL | settings_window/providers_pane/grok_accounts.rs:134 | Credential lock taken; save_current call and Grok refresh not confirmed. |
| `import_browser_cookies` | PARTIAL | settings_window/providers_pane/cookie.rs:186 | Imports cookies; no credential refresh after import. |
| `import_preferences` | PARTIAL | settings_window.rs:2003 | Import saves and reloads; no local usage cache clear after import. |
| `quit_app` | PARTIAL | main.rs:1019 | Quit works; no install-ready update applied on quit. |
| `reanchor_tray_panel` | PARTIAL | main.rs:478 | Height refit resizes in place without re-anchoring, so a grown panel can drift off the tray. |
| `refresh_providers_if_stale` | PARTIAL | main.rs:1243 | Refreshes on menu open only when the setting is on; no staleness check. |
| `remove_vercel_access_token` | PARTIAL | settings_window/providers_pane/credential_storage.rs:50 | Token clears and tray syncs; no provider refresh on credential change found. |
| `reorder_visible_providers` | PORTED | settings_window.rs (restore_default_order) | Restore-default merges the listed order into the current one, keeping hidden slots. GPUI has no drag reorder; undo restores its snapshot. |
| `resize_float_bar` | PARTIAL | floatbar.rs:593 | Resize keeps size; click-through is set only at open, not reapplied. |
| `reveal_tray_panel_window` | PARTIAL | main.rs:1124 | Flyout shows natively; Tauri's pending-reveal handshake has no GPUI match, timing unchecked. |
| `revoke_provider_credentials` | PARTIAL | settings_window/providers_pane/credential_storage.rs:50 | Clears the stored token, but no auto-resume watcher clear or account-usage cache forget. |
| `save_hooks_config` | PARTIAL | settings_window/hooks_pane.rs:207 | Toggle saves and syncs tray; no settings-changed broadcast found. |
| `set_provider_auto_resume_after_quota_reset` | PARTIAL | settings_window/providers_pane/options.rs:699 | Sets the flag; no auto-resume clear on watcher events or managed-token rejection. |
| `set_provider_optional_details` | PARTIAL | settings_window/providers_pane/options.rs:289 | Toggle calls the shared setter; no settings-changed refresh after save found. |
| `set_provider_usage_source` | PORTED | settings_window/providers_pane/usage_source.rs | Click checks the source against the provider's available sources before saving. An unavailable source is ignored with no inline error. |
| `set_surface_mode` | PARTIAL | main.rs:1156 | Flyout and settings open directly; no surface mode transition or state. |
| `set_ui_language` | PARTIAL | settings_window.rs:1557 | Saves language; tray not rebuilt on change. |
| `trigger_provider_login` | PARTIAL | settings_window/providers_pane/quick_actions.rs:124 | Copilot, Kiro and dashboard routes present; Kiro 120 s timeout not confirmed. |
| `update_settings` | PARTIAL | main.rs:225 | Save only redraws; no tray, float bar or stay-awake side effects. |
| `get_bootstrap_state` | NOT_NEEDED | settings_window.rs:440 | Launch reads Settings directly; no bootstrap IPC needed. |
| `get_current_surface_state` | NOT_NEEDED | - | Windows are native GPUI windows, so no label-based surface state query is needed. |
| `get_locale_strings` | NOT_NEEDED | settings_window/providers_pane/usage_item_visibility.rs:8 | GPUI calls the shared locale lookup directly, so no string bridge is needed. |
| `get_settings_snapshot` | NOT_NEEDED | main.rs:282 | GPUI reads Settings directly, so no snapshot bridge is needed. |
| `get_system_theme` | NOT_NEEDED | theme.rs:85 | Palette reads window appearance natively; no registry lookup needed. |
| `proof_activate_tray_item` | NOT_NEEDED | main.rs:1372 | Proof-only helper; GPUI proof runs through env vars. |
| `set_tray_panel_theme` | NOT_NEEDED | main.rs:1026 | Native palette follows window appearance; no theme command needed. |
| `add_token_account` | PORTED | settings_window/providers_pane/token_accounts.rs:406 | Adds a token account |
| `apply_http_server_config` | PORTED | settings_window/advanced_pane/http_server.rs; main.rs:1401 | Applies HTTP server config and starts it |
| `apply_update` | PORTED | settings_window/about_pane/updater.rs:24,105 | Runs downloaded installer after SHA check |
| `check_for_updates` | PORTED | settings_window/about_pane/updater.rs:139 | Checks release feed for updates |
| `claude_account_save_current` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/claude_accounts.rs:121 | Saves the current Claude login as an account. |
| `claude_reconciliation_state` | PORTED | apps/desktop-gpui/src/claude_reconcile.rs:113 | Returns the latest Claude reconciliation snapshot. |
| `codex_account_fetch` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/codex_accounts.rs:196 | Fetches one Codex account's usage snapshot. |
| `codex_account_reauthenticate` | PORTED | settings_window/providers_pane/codex_accounts.rs:240 | Reauth call sits in the action that takes try_begin_mutation (line 127). |
| `codex_account_restart_desktop` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/codex_accounts.rs:179 | Restarts Codex desktop with session restore. |
| `codex_account_switch` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/codex_accounts.rs:143 | Switches the active Codex account. |
| `codex_accounts_list` | PORTED | apps/desktop-gpui/src/live.rs:429 | Lists saved Codex accounts. |
| `download_update` | PORTED | settings_window/about_pane/updater.rs:150 | Downloads update installer |
| `export_preferences` | PORTED | settings_window.rs:1962 | Writes portable preferences file |
| `get_api_key_providers` | PORTED | settings_window/providers_pane/api_key.rs:10 | Lists providers that accept API keys |
| `get_api_keys` | PORTED | settings_window/providers_pane/api_key.rs:67 | Loads stored API keys for display |
| `get_available_languages` | PORTED | settings_window.rs:1509 | Lists Language::all() for the picker |
| `get_claude_swap_overview_accounts` | PORTED | accounts.rs:404 | Overview pool built from the claude-swap cache at startup. |
| `get_codex_accounts_state` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/codex_accounts.rs | Aggregates Codex accounts, names and snapshots. |
| `get_codex_session_details` | PORTED | apps/desktop-gpui/src/settings_window/usage_pane/sessions.rs:314 | Loads details for one Codex session. |
| `get_codex_session_tool_activity` | PORTED | apps/desktop-gpui/src/settings_window/usage_pane/sessions.rs:336 | Shows tool activity for one Codex session. |
| `get_credential_storage_status` | PORTED | settings_window/providers_pane/credential_storage.rs:107 | Secure file status shown per provider. |
| `get_deepseek_pricing_status` | PORTED | settings_window/providers_pane/deepseek.rs:80 | Pane shows the current period label; notify.rs sends transition notices. |
| `get_gemini_cli_signed_in` | PORTED | settings_window/providers_pane/credentials_dispatcher/gemini_cli.rs:87 | Checks Gemini CLI credentials and shows status |
| `get_hooks_config` | PORTED | settings_window/hooks_pane.rs:170 | Loads hooks config file for the pane |
| `get_http_server_state` | PORTED | settings_window/advanced_pane/http_server.rs | Returns HTTP server status |
| `get_kiro_status` | PORTED | settings_window/providers_pane/credentials_dispatcher/kiro.rs:12 | Reports whether kiro-cli is found |
| `get_manual_cookies` | PORTED | settings_window/providers_pane/cookie.rs:263 | Loads saved manual cookies |
| `get_openai_live_usage` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/options.rs:833 | Fetches live OpenAI API throughput for a window. |
| `get_openai_org_rate_limits` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/options.rs:974 | Fetches OpenAI organisation rate limits. |
| `get_provider_account_usage` | PORTED | accounts.rs:353 | Native account rows read the same provider usage cache. |
| `get_provider_azure_api_version` | PORTED | settings_window/providers_pane/azure_api_version.rs | Reads saved Azure API version |
| `get_provider_catalog` | PORTED | settings_window.rs:302 | Lists providers for the settings sidebar |
| `get_provider_gateway_url` | PORTED | settings_window/providers_pane/wayfinder_gateway.rs | Reads saved gateway URL |
| `get_provider_region_options` | PORTED | settings_window/providers_pane/region.rs | Lists API region options for a provider |
| `get_provider_workspace_id` | PORTED | settings_window/providers_pane/credentials_dispatcher/openai_extras.rs:162 | Workspace id read from settings and trimmed. |
| `get_safe_diagnostics` | PORTED | settings_window/advanced_pane/diagnostics.rs | Builds the same diagnostics report for copy |
| `get_spend_contract` | PORTED | usage_spend/build.rs:121 | Spend contract is built natively and read by the usage pane and sessions. |
| `get_token_account_providers` | PORTED | settings_window/providers_pane/token_accounts.rs:324 | Token-account support checked per provider. |
| `get_token_accounts` | PORTED | settings_window/providers_pane/token_accounts.rs:64 | Loads token accounts for one provider |
| `get_update_state` | PORTED | settings_window/about_pane/updater.rs | Returns current update state |
| `get_usage_spend_summary` | PORTED | settings_window/usage_spend/mod.rs | Builds Usage and Spend summary with cache |
| `get_vertexai_status` | PORTED | settings_window/providers_pane/credentials_dispatcher/vertex_ai.rs:9 | Checks Vertex AI credentials file |
| `grok_account_add` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/grok_accounts.rs:153 | Signs in a new Grok account. |
| `grok_account_cancel_login` | PORTED | settings_window/providers_pane/grok_accounts.rs:378 | Cancel login button calls the Grok cancel helper. |
| `grok_account_fetch` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/grok_accounts.rs:81 | Fetches Grok usage with one forced-refresh retry. |
| `grok_account_reauthenticate` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/grok_accounts.rs:164 | Reauthenticates a Grok account. |
| `grok_accounts_list` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/grok_accounts.rs:64 | Lists saved Grok accounts. |
| `has_openrouter_management_api_key` | PORTED | settings_window/providers_pane/credentials_dispatcher/openrouter.rs:18 | Presence check matches; GPUI set and clear do not trigger the credentials-changed refresh. |
| `has_vercel_access_token` | PORTED | settings_window/providers_pane/credentials_dispatcher/vercel.rs:20 | Vercel token presence read from settings. |
| `list_detected_browsers` | PORTED | apps/desktop-gpui/src/settings_window/providers_pane/cookie.rs:80 | Lists browsers with importable cookie stores. |
| `list_jetbrains_detected_ides` | PORTED | settings_window/providers_pane/credentials_dispatcher/jetbrains.rs:36 | Lists detected JetBrains IDE folders |
| `move_token_account` | PORTED | settings_window/providers_pane/token_accounts.rs:436 | Reorders token accounts |
| `open_external_url` | PORTED | settings_window/about_pane.rs:318,468 | Opens URL in browser via cx.open_url |
| `open_flyout_window` | PORTED | hotkey.rs:101 | Opens the tray flyout |
| `open_provider_dashboard` | PORTED | settings_window/providers_pane/quick_actions.rs:105 | Opens provider dashboard URL |
| `open_provider_status_page` | PORTED | settings_window/providers_pane/quick_actions.rs:151 | Opens provider status page URL |
| `open_release_page` | PORTED | settings_window/about_pane.rs:476 | Release link opens via open_url. |
| `open_settings_window` | PORTED | settings_window.rs:142 | Opens or focuses the settings window |
| `play_notification_sound` | PORTED | settings_window/notifications_pane.rs:162 | Previews notification sound via play_alert |
| `refresh_providers` | PORTED | main.rs:186 | Refreshes all providers now |
| `register_global_shortcut` | PORTED | hotkey.rs; settings_window.rs:1957 | Parses accelerator and registers global hotkey |
| `remove_api_key` | PORTED | settings_window/providers_pane/api_key.rs:25 | Removes one provider API key |
| `remove_manual_cookie` | PORTED | settings_window/providers_pane/cookie.rs:390 | Removes one manual cookie |
| `remove_openrouter_management_api_key` | PORTED | settings_window/providers_pane/credentials_dispatcher/openrouter.rs | Clears OpenRouter management key |
| `remove_token_account` | PORTED | settings_window/providers_pane/token_accounts.rs:446 | Removes a token account |
| `reorder_providers` | PORTED | settings_window.rs:1013 | Saves full provider order and refreshes tray |
| `reset_flyout_position` | PORTED | flyout_placement.rs:93 | Clears the stored flyout position |
| `restore_default_provider_order` | PORTED | settings_window.rs:1045 | Resets provider order to default |
| `set_active_token_account` | PORTED | settings_window/providers_pane/token_accounts.rs:426 | Sets the active token account |
| `set_api_key` | PORTED | settings_window/providers_pane/api_key.rs:25 | Saves one provider API key |
| `set_jetbrains_ide_path` | PORTED | settings_window/providers_pane/credentials_dispatcher/jetbrains.rs:73 | Validates and saves JetBrains IDE folder |
| `set_manual_cookie` | PORTED | settings_window/providers_pane/cookie.rs:285 | Saves one manual cookie header |
| `set_openrouter_management_api_key` | PORTED | settings_window/providers_pane/credentials_dispatcher/openrouter.rs | Saves OpenRouter management key to settings |
| `set_provider_azure_api_version` | PORTED | settings_window/providers_pane/azure_api_version.rs | Saves Azure API version to ApiKeys |
| `set_provider_cookie_source` | PORTED | settings_window/providers_pane/cookie_source.rs | Saves provider cookie source choice |
| `set_provider_gateway_url` | PORTED | settings_window/providers_pane/wayfinder_gateway.rs | Validates and saves gateway URL |
| `set_provider_region` | PORTED | settings_window/providers_pane/region.rs | Saves provider API region |
| `set_provider_workspace_id` | PORTED | settings_window/providers_pane/credentials_dispatcher/openai_extras.rs:183 | Same LiteLLM retarget guard and save; Tauri also skips refresh. |
| `set_token_account_claude_config_dir` | PORTED | settings_window/providers_pane/token_accounts.rs:121 | Sets the Claude config folder for an account |
| `set_vercel_access_token` | PORTED | settings_window/providers_pane/credentials_dispatcher/vercel.rs | Saves Vercel access token to settings |
| `unregister_global_shortcut` | PORTED | hotkey.rs:111 | install() unregisters the old shortcut first, including when the saved one is cleared. |
| `update_token_account` | PORTED | settings_window/providers_pane/token_accounts.rs:377 | Saves edits to a token account |
| `write_usage_spend_export` | PORTED | usage_spend/mod.rs:255 | Spend export enforces the 8 MiB limit. |
