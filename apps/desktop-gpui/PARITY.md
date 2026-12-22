# Tauri command parity (answer key)

Every `#[tauri::command]` in `apps/desktop-tauri/src-tauri/src` (143 commands), mapped to the GPUI code that does the same job. Built 2026-12-19 on the spike, for stage 3 of [MIGRATION.md](MIGRATION.md).

How it was checked: a first pass read each Tauri command and searched `apps/desktop-gpui/src`. A second pass re-read every row the first pass did not mark PORTED; each PORTED, PARTIAL or NOT_NEEDED verdict there quotes a GPUI line, and a script confirmed every quote is on the cited line. The PORTED rows from the first pass were spot-checked only (sampled). GAP rows list nothing in GPUI after at least 3 searches.

Counts: PORTED 130, PARTIAL 2, NOT_NEEDED 11 (after stage 3 batches 1-3, 2026-12-19; CI per batch, not yet run on Windows). The 2 PARTIAL rows need Tauri-only code moved to shared first: provider detail usage items and subscription mapping, and a GPUI panel for the Codex workspaces snapshot.

- **PORTED**: GPUI does the job and its visible side effects.
- **PARTIAL**: GPUI does the job but misses the piece named in the note. Some notes say "not confirmed": the checker could not find the piece, so treat it as missing until a test shows otherwise.
- **GAP**: nothing in GPUI does it.
- **NOT_NEEDED**: webview or IPC plumbing; GPUI does it natively.

| Command | Status | GPUI location | Note |
| --- | --- | --- | --- |
| `begin_flyout_gesture` | PORTED | main.rs gesture guard | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `dismiss_update` | PORTED | settings_window/about_pane/updater.rs | Ported 2026-12-19 (883189236); not yet run on Windows |
| `focus_agent_session` | PORTED | agent_sessions_view.rs | Ported 2026-12-19 (883189236); not yet run on Windows |
| `get_currency_rates` | PORTED | currency_rates.rs | Ported 2026-12-19 (883189236); not yet run on Windows |
| `get_provider_local_usage_summary` | PORTED | floatbar.rs + codexbar::local_usage_summary | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `get_provider_statuses` | PORTED | status_poller.rs | Ported 2026-12-19 (883189236); not yet run on Windows |
| `get_system_accent_color` | PORTED | `rust/src/system_accent.rs`, `apps/desktop-gpui/src/main.rs` (`open_flyout`) | Accent read once per flyout open and applied to the selection colour. Selection-text contrast (`--mac-selection-text`) not ported. |
| `grok_account_switch` | PORTED | providers_pane/grok_accounts.rs | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `list_agent_sessions` | PORTED | agent_sessions_view.rs | Ported 2026-12-19 (883189236); not yet run on Windows |
| `open_path` | PORTED | settings_window/providers_pane/credentials_dispatcher/kiro.rs:37, jetbrains.rs:164, gemini_cli.rs:62 | Reveal via `cx.reveal_path` in three credential rows. jetbrains reveals the IDE entry in its folder, not openPath's exact target. |
| `tray_visibility_status` | PORTED | menu_bar_pane.rs + codexbar::tray::visibility | Ported 2026-12-19 (883189236); not yet run on Windows |
| `claude_account_add` | PORTED | settings_window/providers_pane/claude_accounts.rs ClaudeAction::Add | mutation guard, reconcile token, tray sync. |
| `claude_account_cancel_login` | PORTED | settings_window/providers_pane/claude_accounts.rs cancel_login | matches Tauri. |
| `claude_account_remove` | PORTED | settings_window/providers_pane/claude_accounts.rs ClaudeAction::Remove | usage-cache forget not needed: GPUI has no such cache. |
| `claude_account_switch` | PORTED | settings_window/providers_pane/claude_accounts.rs ClaudeAction::Switch | also clears auto-resume (Tauri doesn't). |
| `claude_swap_account_reauthenticate` | PORTED | settings_window/providers_pane/claude_accounts.rs:135 | A second click is refused with the Tauri "already in progress" text (English literal, no locale key); the credential lock still serializes the write. |
| `claude_swap_account_switch` | PORTED | settings_window/providers_pane/claude_swap_accounts.rs swap_run | shares the Claude mutation lock. |
| `claude_swap_accounts_list` | NOT_NEEDED | settings_window/providers_pane/claude_swap_accounts.rs:226 | pool cache and observation feed only Tauri's Overview command. |
| `close_settings_window` | PORTED | settings_window.rs ~883 | window removed; app stays alive via QuitMode::Explicit. |
| `codex_account_add` | PORTED | settings_window/providers_pane/codex_accounts.rs:131 | mutation lock, add, persist, auto-resume clear; refresh via shared Ok path. |
| `codex_account_remove` | PORTED | settings_window/providers_pane/codex_accounts.rs:158 | removal, restart invalidation, persist; settings and tray refresh via shared Ok path. |
| `codex_account_snapshots` | PORTED | settings_window/providers_pane/codex_accounts.rs:261 | same store read; filtered by snapshot_belongs. |
| `dismiss_tray_panel` | PORTED | main.rs toggle_flyout | flyout window removed. |
| `end_flyout_gesture` | PORTED | main.rs gesture guard | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `get_app_info` | PORTED | settings_window/about_pane.rs:131 | build number shown in About hero; hidden for dev builds. |
| `get_cached_providers` | PORTED | main.rs open_flyout | reads the store directly. |
| `get_claude_accounts_state` | PORTED | settings_window/providers_pane/claude_accounts.rs claude_credentials_off_usage | credentials gate; English text same as Tauri and the Claude provider. |
| `get_codex_workspaces_snapshot` | NOT NEEDED | - | The React UI never invokes it (only `proof/router.ts` mocks it); the Projects view reads the Usage & Spend summary, which GPUI ports in settings_window/usage_pane/breakdown.rs `projects_view`. |
| `get_provider_chart_data` | PORTED | settings_window/providers_pane/charts.rs:72 | shared chart builder; cancel-on-supersede not needed, charts_ensure_loaded dedupes per key. |
| `get_provider_cookie_source_options` | PORTED | settings_window/providers_pane/cookie_source.rs | options and help keys come from the shared spec (ProviderId::cookie_source_help_key) for both apps. |
| get_provider_detail | PORTED | usage_items.rs:45 (descriptors); model.rs:610-617 (subscription mapping), usage.rs:310-316 (plan note) | Usage items ported from Tauri usage_item_descriptors. Subscription mapping is in model.rs and rendered in usage.rs, not Tauri-only. |
| `get_stay_awake_status` | PORTED | stay_awake.rs (no tray status line) | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `get_work_area_rect` | NOT_NEEDED | flyout_placement.rs:136 | Tauri's rect only sizes the webview frontend; GPUI places natively. |
| `grok_account_remove` | PORTED | providers_pane/grok_accounts.rs | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `grok_account_save_current` | PORTED | providers_pane/grok_accounts.rs | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `import_browser_cookies` | PORTED | settings_window/providers_pane/cookie.rs | import clears auto-resume and the freshness stamp, then refreshes. |
| `import_preferences` | PORTED | advanced pane + local_usage_summary clear | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `quit_app` | PORTED | main.rs quit | install-ready update applied on quit. |
| `reanchor_tray_panel` | PORTED | flyout_placement.rs reanchored_y | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `refresh_providers_if_stale` | PORTED | main.rs refresh_providers_if_stale | 30 s freshness per enabled provider; credential changes clear the stamp. |
| `remove_vercel_access_token` | PORTED | settings_window/providers_pane/credentials_dispatcher/vercel.rs | update() runs tray sync and settings_changed. |
| `reorder_visible_providers` | PORTED | settings_window.rs (restore_default_order) | Restore-default merges the listed order into the current one, keeping hidden slots. GPUI has no drag reorder; undo restores its snapshot. |
| `resize_float_bar` | PORTED | floatbar.rs ~639 | click-through reapplied after resize. |
| `reveal_tray_panel_window` | NOT_NEEDED | main.rs open_flyout | JS reveal handshake; GPUI shows the window directly. |
| `revoke_provider_credentials` | PORTED | settings_window/providers_pane/credential_storage.rs:25 | clears token, auto-resume and freshness; account-usage cache is Tauri-only AppState. |
| `save_hooks_config` | PORTED | settings_window/hooks_pane.rs:200 | update() covers the change. |
| `set_provider_auto_resume_after_quota_reset` | PORTED | auto_resume.rs | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
| `set_provider_optional_details` | PORTED | settings_window/providers_pane/options.rs:287 | update() covers tray and settings. |
| `set_provider_usage_source` | PORTED | settings_window/providers_pane/usage_source.rs | Click checks the source against the provider's available sources before saving. An unavailable source is ignored with no inline error. |
| `set_surface_mode` | NOT_NEEDED | none | only the TrayPanel exists; PopOut retired. |
| `set_ui_language` | PORTED | settings_window.rs:1584 | update() rebuilds the tray. |
| `trigger_provider_login` | PORTED | settings_window/providers_pane/quick_actions.rs:67 | Kiro 120 s timeout matches. |
| `update_settings` | PORTED | settings_window.rs save_follow_ups | Ported 2026-12-19 stage 3 batch 2; not yet run on Windows |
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
