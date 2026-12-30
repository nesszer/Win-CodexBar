import { invoke } from "@tauri-apps/api/core";
import type {
  HooksConfigSave,
  HooksConfigSnapshot,
  HttpServerConfig,
  HttpServerSnapshot,
  HttpServerSnapshotWire,
  ClaudeAccount,
  ClaudeReconciliationSnapshot,
  GrokAccount,
  GrokAccountUsage,
  ClaudeSwapAccountsState,
  ApiKeyInfoBridge,
  ApiKeyProviderInfoBridge,
  AppInfoBridge,
  BootstrapState,
  BootstrapStateWire,
  CurrentSurfaceState,
  CurrentSurfaceStateWire,
  CookieInfoBridge,
  CookieSignInOutcome,
  DetectedBrowserBridge,
  ErrorReportingConfigBridge,
  Language,
  LocaleStrings,
  NotificationSoundEvent,
  ProviderBrowserChoice,
  ProviderStatusEntry,
  ProviderStatusEntryWire,
  ProviderChartData,
  ProviderDetail,
  ProviderLocalUsageSummary,
  ProviderSummary,
  ProviderUsageSnapshot,
  ProviderTokenAccountsBridge,
  ProviderAccountUsageBridge,
  ClaudeSwapOverviewAccountsBridge,
  TokenAccountSupportBridge,
  SettingsSnapshot,
  SettingsSnapshotWire,
  SettingsUpdate,
  SurfaceMode,
  SurfaceTargetForMode,
  VisibleSurfaceMode,
  UpdateStatePayload,
  CookieSourceOption,
  RegionOption,
  CredentialStorageStatus,
  WorkAreaRect,
  AgentSession,
  AgentSessionDiscoveryResult,
  SessionFocusResult,
  TrayVisibilityStatusDto,
  UsageSpendSummary,
  CodexSessionDetailCheckpoint,
  CodexSessionDetails,
  CodexSessionToolActivity,
  CodexAccount,
  CodexAccountUsageSnapshot,
  CodexAccountsStateBridge,
  CodexSwitchResult,
  DeepSeekPricingStatus,
  DeepSeekPricingStatusWire,
  CurrencyRatesSnapshot,
  OrgRateLimitsSnapshot,
  ProviderThroughputSnapshot,
} from "../types/bridge";
import {
  toBootstrapState,
  toCurrentSurfaceState,
  toDeepSeekPricingStatus,
  toHttpServerSnapshot,
  toProviderStatusEntries,
  toSettingsSnapshot,
} from "./settingsWire";
import { COMMANDS } from "../types/generated/bridgeNames";

export const claudeAccountsList = () => invoke<ClaudeAccount[]>(COMMANDS.get_claude_accounts_state);
export const claudeReconciliationState = () =>
  invoke<ClaudeReconciliationSnapshot | null>(COMMANDS.claude_reconciliation_state);
export const claudeAccountAdd = () => invoke<void>(COMMANDS.claude_account_add);
export const claudeAccountReauthenticate = (id: string) => invoke<void>(COMMANDS.claude_account_add, { id });
export const claudeAccountCancelLogin = () => invoke<void>(COMMANDS.claude_account_cancel_login);
export const claudeAccountSaveCurrent = () => invoke<void>(COMMANDS.claude_account_save_current);
export const claudeAccountRemove = (id: string) => invoke<void>(COMMANDS.claude_account_remove, { id });
export const claudeAccountSwitch = (id: string) =>
  invoke<ClaudeReconciliationSnapshot>(COMMANDS.claude_account_switch, { id });
export const grokAccountsList = () => invoke<GrokAccount[]>(COMMANDS.grok_accounts_list);
export const grokAccountAdd = () => invoke<void>(COMMANDS.grok_account_add);
export const grokAccountReauthenticate = (id: string) => invoke<void>(COMMANDS.grok_account_reauthenticate, { id });
export const grokAccountCancelLogin = () => invoke<void>(COMMANDS.grok_account_cancel_login);
export const grokAccountSaveCurrent = () => invoke<void>(COMMANDS.grok_account_save_current);
export const grokAccountRemove = (id: string) => invoke<void>(COMMANDS.grok_account_remove, { id });
export const grokAccountSwitch = (id: string) => invoke<void>(COMMANDS.grok_account_switch, { id });
export const grokAccountFetch = (id: string) =>
  invoke<GrokAccountUsage>(COMMANDS.grok_account_fetch, { id });
export const claudeSwapAccountsList = () =>
  invoke<ClaudeSwapAccountsState>(COMMANDS.claude_swap_accounts_list);
export const claudeSwapAccountSwitch = (slot: number) =>
  invoke<ClaudeReconciliationSnapshot>(COMMANDS.claude_swap_account_switch, { slot });
export const claudeSwapAccountReauthenticate = (slot: number) =>
  invoke<ClaudeReconciliationSnapshot>(COMMANDS.claude_swap_account_reauthenticate, { slot });

export function getBootstrapState(): Promise<BootstrapState> {
  return invoke<BootstrapStateWire>(COMMANDS.get_bootstrap_state).then(toBootstrapState);
}

export function getProviderStatuses(): Promise<ProviderStatusEntry[]> {
  return invoke<ProviderStatusEntryWire[]>(COMMANDS.get_provider_statuses).then(toProviderStatusEntries);
}

export function reorderProviders(ids: string[]): Promise<ProviderSummary[]> {
  return invoke<ProviderSummary[]>(COMMANDS.reorder_providers, { ids });
}

/** Settings sidebar reorder: `ids` is the full listed order; hidden providers keep their slots. */
export function reorderVisibleProviders(ids: string[]): Promise<ProviderSummary[]> {
  return invoke<ProviderSummary[]>(COMMANDS.reorder_visible_providers, { ids });
}

/** Restore the built-in order for the providers the Settings sidebar lists. */
export function restoreDefaultProviderOrder(): Promise<ProviderSummary[]> {
  return invoke<ProviderSummary[]>(COMMANDS.restore_default_provider_order);
}

export function getSettingsSnapshot(): Promise<SettingsSnapshot> {
  return invoke<SettingsSnapshotWire>(COMMANDS.get_settings_snapshot).then(toSettingsSnapshot);
}

export function getCurrencyRates(preferredCurrencyCode: string): Promise<CurrencyRatesSnapshot> {
  return invoke<CurrencyRatesSnapshot>(COMMANDS.get_currency_rates, { preferredCurrencyCode });
}

export function getStayAwakeStatus(): Promise<boolean> {
  return invoke<boolean>(COMMANDS.get_stay_awake_status);
}

export function getHttpServerState(): Promise<HttpServerSnapshot> {
  return invoke<HttpServerSnapshotWire>(COMMANDS.get_http_server_state).then(toHttpServerSnapshot);
}

export function applyHttpServerConfig(
  config: HttpServerConfig,
  overwrite: boolean,
): Promise<HttpServerSnapshot> {
  return invoke<HttpServerSnapshotWire>(COMMANDS.apply_http_server_config, {
    config,
    overwrite,
  }).then(toHttpServerSnapshot);
}

export function getHooksConfig(): Promise<HooksConfigSnapshot> {
  return invoke<HooksConfigSnapshot>(COMMANDS.get_hooks_config);
}

export function saveHooksConfig(request: HooksConfigSave): Promise<HooksConfigSnapshot> {
  return invoke<HooksConfigSnapshot>(COMMANDS.save_hooks_config, { request });
}

export function updateSettings(
  patch: SettingsUpdate,
): Promise<SettingsSnapshot> {
  return invoke<SettingsSnapshotWire>(COMMANDS.update_settings, { patch }).then(toSettingsSnapshot);
}

export function getTrayVisibilityStatus(): Promise<TrayVisibilityStatusDto> {
  return invoke<TrayVisibilityStatusDto>(COMMANDS.tray_visibility_status);
}

export function listAgentSessions(): Promise<AgentSessionDiscoveryResult> {
  return invoke<AgentSessionDiscoveryResult>(COMMANDS.list_agent_sessions);
}

export function focusAgentSession(
  session: AgentSession,
): Promise<SessionFocusResult> {
  return invoke<SessionFocusResult>(COMMANDS.focus_agent_session, { session });
}

export function setSurfaceMode<M extends VisibleSurfaceMode>(
  mode: M,
  target: SurfaceTargetForMode<M>,
): Promise<SurfaceMode> {
  return invoke<SurfaceMode>(COMMANDS.set_surface_mode, { mode, target });
}

export function dismissTrayPanel(): Promise<void> {
  return invoke<void>(COMMANDS.dismiss_tray_panel);
}

/** Suppress flyout blur-dismiss while a resize/drag gesture is in flight. */
export function beginFlyoutGesture(): Promise<void> {
  return invoke<void>(COMMANDS.begin_flyout_gesture);
}
export function endFlyoutGesture(): Promise<void> {
  return invoke<void>(COMMANDS.end_flyout_gesture);
}

export function openSettingsWindow(tab: string): Promise<void> {
  return invoke<void>(COMMANDS.open_settings_window, { tab });
}

export function closeSettingsWindow(): Promise<void> {
  return invoke<void>(COMMANDS.close_settings_window);
}

export function getCurrentSurfaceState(): Promise<CurrentSurfaceState> {
  return invoke<CurrentSurfaceStateWire>(COMMANDS.get_current_surface_state).then(toCurrentSurfaceState);
}

export function refreshProviders(): Promise<void> {
  return invoke<void>(COMMANDS.refresh_providers);
}

export function refreshProvidersIfStale(): Promise<void> {
  return invoke<void>(COMMANDS.refresh_providers_if_stale);
}

export function getCachedProviders(): Promise<ProviderUsageSnapshot[]> {
  return invoke<ProviderUsageSnapshot[]>(COMMANDS.get_cached_providers);
}

export function getDeepSeekPricingStatus(): Promise<DeepSeekPricingStatus | null> {
  return invoke<DeepSeekPricingStatusWire | null>(COMMANDS.get_deepseek_pricing_status).then(
    toDeepSeekPricingStatus,
  );
}

export function getWorkAreaRect(): Promise<WorkAreaRect> {
  return invoke<WorkAreaRect>(COMMANDS.get_work_area_rect);
}

export function getCredentialStorageStatus(): Promise<CredentialStorageStatus> {
  return invoke<CredentialStorageStatus>(COMMANDS.get_credential_storage_status);
}

export function getUpdateState(): Promise<UpdateStatePayload> {
  return invoke<UpdateStatePayload>(COMMANDS.get_update_state);
}

export function checkForUpdates(): Promise<UpdateStatePayload> {
  return invoke<UpdateStatePayload>(COMMANDS.check_for_updates);
}

export function downloadUpdate(): Promise<UpdateStatePayload> {
  return invoke<UpdateStatePayload>(COMMANDS.download_update);
}

export function applyUpdate(): Promise<void> {
  return invoke<void>(COMMANDS.apply_update);
}

export function dismissUpdate(): Promise<UpdateStatePayload> {
  return invoke<UpdateStatePayload>(COMMANDS.dismiss_update);
}

export function openReleasePage(): Promise<void> {
  return invoke<void>(COMMANDS.open_release_page);
}

export function openExternalUrl(url: string): Promise<void> {
  return invoke<void>(COMMANDS.open_external_url, { url });
}

// ── Credential store bridge ──────────────────────────────────────────

export function getApiKeys(): Promise<ApiKeyInfoBridge[]> {
  return invoke<ApiKeyInfoBridge[]>(COMMANDS.get_api_keys);
}

export function getApiKeyProviders(): Promise<ApiKeyProviderInfoBridge[]> {
  return invoke<ApiKeyProviderInfoBridge[]>(COMMANDS.get_api_key_providers);
}

export function setApiKey(
  providerId: string,
  apiKey: string,
  label?: string,
): Promise<ApiKeyInfoBridge[]> {
  return invoke<ApiKeyInfoBridge[]>(COMMANDS.set_api_key, {
    providerId,
    apiKey,
    label: label ?? null,
  });
}

export function removeApiKey(providerId: string): Promise<ApiKeyInfoBridge[]> {
  return invoke<ApiKeyInfoBridge[]>(COMMANDS.remove_api_key, { providerId });
}

export function hasOpenRouterManagementApiKey(): Promise<boolean> {
  return invoke<boolean>(COMMANDS.has_openrouter_management_api_key);
}

export function setOpenRouterManagementApiKey(apiKey: string): Promise<void> {
  return invoke<void>(COMMANDS.set_openrouter_management_api_key, { apiKey });
}

export function removeOpenRouterManagementApiKey(): Promise<void> {
  return invoke<void>(COMMANDS.remove_openrouter_management_api_key);
}

export function hasVercelAccessToken(): Promise<boolean> {
  return invoke<boolean>(COMMANDS.has_vercel_access_token);
}

export function setVercelAccessToken(accessToken: string): Promise<void> {
  return invoke<void>(COMMANDS.set_vercel_access_token, { accessToken });
}

export function removeVercelAccessToken(): Promise<void> {
  return invoke<void>(COMMANDS.remove_vercel_access_token);
}

export function getManualCookies(): Promise<CookieInfoBridge[]> {
  return invoke<CookieInfoBridge[]>(COMMANDS.get_manual_cookies);
}

export function setManualCookie(
  providerId: string,
  cookieHeader: string,
): Promise<CookieInfoBridge[]> {
  return invoke<CookieInfoBridge[]>(COMMANDS.set_manual_cookie, {
    providerId,
    cookieHeader,
  });
}

export function removeManualCookie(
  providerId: string,
): Promise<CookieInfoBridge[]> {
  return invoke<CookieInfoBridge[]>(COMMANDS.remove_manual_cookie, { providerId });
}

/** With `providerId`, also lists a desktop app store only that provider may use. */
export function listDetectedBrowsers(
  providerId?: string,
): Promise<DetectedBrowserBridge[]> {
  return invoke<DetectedBrowserBridge[]>(COMMANDS.list_detected_browsers, {
    providerId: providerId ?? null,
  });
}

export function importBrowserCookies(
  providerId: string,
  browserType: string,
): Promise<CookieInfoBridge[]> {
  return invoke<CookieInfoBridge[]>(COMMANDS.import_browser_cookies, {
    providerId,
    browserType,
  });
}

/** Opens a private sign-in window and resolves when it closes. */
export function startCookieSignIn(providerId: string): Promise<CookieSignInOutcome> {
  return invoke<CookieSignInOutcome>(COMMANDS.start_cookie_sign_in, { providerId });
}

export function cancelCookieSignIn(): Promise<void> {
  return invoke<void>(COMMANDS.cancel_cookie_sign_in);
}

/** CLI id of the provider whose sign-in window is currently open, or null. */
export function getCookieSignInState(): Promise<string | null> {
  return invoke<string | null>(COMMANDS.get_cookie_sign_in_state);
}

export function getAppInfo(): Promise<AppInfoBridge> {
  return invoke<AppInfoBridge>(COMMANDS.get_app_info);
}

export function getErrorReportingConfig(): Promise<ErrorReportingConfigBridge> {
  return invoke<ErrorReportingConfigBridge>(COMMANDS.get_error_reporting_config);
}

export function getProviderChartData(
  providerId: string,
  accountEmail?: string,
): Promise<ProviderChartData> {
  return invoke<ProviderChartData>(COMMANDS.get_provider_chart_data, { providerId, accountEmail });
}

export function getProviderLocalUsageSummary(
  providerId: string,
): Promise<ProviderLocalUsageSummary | null> {
  return invoke<ProviderLocalUsageSummary | null>(COMMANDS.get_provider_local_usage_summary, { providerId });
}

/** `period` is a raw reporting period; omitted means the saved `costReportingPeriod`. */
export function getUsageSpendSummary(options?: { period?: string; forceRefresh?: boolean }): Promise<UsageSpendSummary> {
  return invoke<UsageSpendSummary>(COMMANDS.get_usage_spend_summary, {
    period: options?.period ?? null,
    forceRefresh: options?.forceRefresh ?? null,
  });
}

/** Native tool operations of one Codex conversation, read on demand. */
export function getCodexSessionToolActivity(
  sessionId: string,
  historyDays?: number,
): Promise<CodexSessionToolActivity> {
  return invoke<CodexSessionToolActivity>(COMMANDS.get_codex_session_tool_activity, {
    sessionId,
    historyDays: historyDays ?? null,
  });
}

/**
 * Request-level usage of one Codex conversation, read on demand. Rejects with a
 * `CodexSessionDetailError` code; `sourceChanged` means the logs moved past
 * the summary in `checkpoint`.
 */
export function getCodexSessionDetails(
  sessionId: string,
  checkpoint: CodexSessionDetailCheckpoint,
  historyDays?: number,
): Promise<CodexSessionDetails> {
  return invoke<CodexSessionDetails>(COMMANDS.get_codex_session_details, {
    sessionId,
    historyDays: historyDays ?? null,
    checkpoint,
  });
}

export function writeUsageSpendExport(path: string, payload: string): Promise<void> {
  return invoke<void>(COMMANDS.write_usage_spend_export, { path, payload });
}

/** Write portable preferences to `path`; resolves with how many were exported. */
export function exportPreferences(path: string): Promise<number> {
  return invoke<number>(COMMANDS.export_preferences, { path });
}

/** Apply the preferences file at `path`; the shell validates before saving anything. */
export function importPreferences(path: string): Promise<SettingsSnapshot> {
  return invoke<SettingsSnapshotWire>(COMMANDS.import_preferences, { path }).then(toSettingsSnapshot);
}

// ── Token account bridge ─────────────────────────────────────────────

export function getTokenAccountProviders(): Promise<TokenAccountSupportBridge[]> {
  return invoke<TokenAccountSupportBridge[]>(COMMANDS.get_token_account_providers);
}

export function getTokenAccounts(
  providerId: string,
): Promise<ProviderTokenAccountsBridge> {
  return invoke<ProviderTokenAccountsBridge>(COMMANDS.get_token_accounts, { providerId });
}

/** Last successful usage per saved token account. Reads the cache only; never fetches. */
export function getProviderAccountUsage(providerId: string): Promise<ProviderAccountUsageBridge> {
  return invoke<ProviderAccountUsageBridge>(COMMANDS.get_provider_account_usage, { providerId });
}

/** claude-swap/tcr pool accounts and their last usage. Reads the cache only; never fetches. */
export function getClaudeSwapOverviewAccounts(): Promise<ClaudeSwapOverviewAccountsBridge> {
  return invoke<ClaudeSwapOverviewAccountsBridge>(COMMANDS.get_claude_swap_overview_accounts);
}

export function addTokenAccount(
  providerId: string,
  label: string,
  token: string,
): Promise<ProviderTokenAccountsBridge> {
  return invoke<ProviderTokenAccountsBridge>(COMMANDS.add_token_account, {
    providerId,
    label,
    token,
  });
}

/**
 * Edit a saved account in place. A blank `label` keeps the saved label; a
 * `null` or blank `token` keeps the saved credential, which is never returned.
 */
export function updateTokenAccount(
  providerId: string,
  accountId: string,
  label: string,
  token: string | null,
): Promise<ProviderTokenAccountsBridge> {
  return invoke<ProviderTokenAccountsBridge>(COMMANDS.update_token_account, {
    providerId,
    accountId,
    label,
    token,
  });
}

/** Move a saved account to `index` in the list; the active account does not change. */
export function moveTokenAccount(
  providerId: string,
  accountId: string,
  index: number,
): Promise<ProviderTokenAccountsBridge> {
  return invoke<ProviderTokenAccountsBridge>(COMMANDS.move_token_account, {
    providerId,
    accountId,
    index,
  });
}

export function removeTokenAccount(
  providerId: string,
  accountId: string,
): Promise<ProviderTokenAccountsBridge> {
  return invoke<ProviderTokenAccountsBridge>(COMMANDS.remove_token_account, {
    providerId,
    accountId,
  });
}

export function setActiveTokenAccount(
  providerId: string,
  accountId: string,
): Promise<ProviderTokenAccountsBridge> {
  return invoke<ProviderTokenAccountsBridge>(COMMANDS.set_active_token_account, {
    providerId,
    accountId,
  });
}

export function setTokenAccountClaudeConfigDir(
  providerId: string,
  accountId: string,
  directory: string | null,
): Promise<ProviderTokenAccountsBridge> {
  return invoke<ProviderTokenAccountsBridge>(COMMANDS.set_token_account_claude_config_dir, {
    providerId,
    accountId,
    directory,
  });
}
// ── Phase 5 — i18n ────────────────────────────────────────────────────

export function getLocaleStrings(
  language?: Language | null,
): Promise<LocaleStrings> {
  return invoke<LocaleStrings>(COMMANDS.get_locale_strings, {
    language: language ?? null,
  });
}

export function setUiLanguage(language: Language): Promise<void> {
  return invoke<void>(COMMANDS.set_ui_language, { language });
}

// ── Phase 6b — provider detail pane ──────────────────────────────────

export function getProviderDetail(providerId: string): Promise<ProviderDetail> {
  return invoke<ProviderDetail>(COMMANDS.get_provider_detail, { providerId });
}

export function openProviderDashboard(providerId: string): Promise<void> {
  return invoke<void>(COMMANDS.open_provider_dashboard, { providerId });
}

export function openProviderStatusPage(providerId: string): Promise<void> {
  return invoke<void>(COMMANDS.open_provider_status_page, { providerId });
}

export function triggerProviderLogin(providerId: string): Promise<void> {
  return invoke<void>(COMMANDS.trigger_provider_login, { providerId });
}

export function revokeProviderCredentials(providerId: string): Promise<void> {
  return invoke<void>(COMMANDS.revoke_provider_credentials, { providerId });
}

// ── Phase 6c — cookie source & region pickers ────────────────────────

export function getProviderCookieSourceOptions(
  providerId: string,
): Promise<CookieSourceOption[]> {
  return invoke<CookieSourceOption[]>(COMMANDS.get_provider_cookie_source_options, {
    providerId,
  });
}

export function getProviderBrowserChoice(
  providerId: string,
): Promise<ProviderBrowserChoice> {
  return invoke<ProviderBrowserChoice>(COMMANDS.get_provider_browser_choice, {
    providerId,
  });
}

export function getProviderRegionOptions(providerId: string): Promise<RegionOption[]> {
  return invoke<RegionOption[]>(COMMANDS.get_provider_region_options, { providerId });
}

export function setProviderUsageSource(providerId: string, source: string): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_usage_source, { providerId, source });
}

export function setProviderOptionalDetails(
  providerId: string,
  enabled: boolean,
): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_optional_details, { providerId, enabled });
}

/** On-demand Tokens/min window for OpenAI API Live Usage; 15, 60 or 360 minutes. */
export function getOpenAiLiveUsage(windowMinutes: 15 | 60 | 360): Promise<ProviderThroughputSnapshot> {
  return invoke<ProviderThroughputSnapshot>(COMMANDS.get_openai_live_usage, { windowMinutes });
}

/** Organization project caps; the caller skips this when a project scope is saved. */
export function getOpenAiOrgRateLimits(): Promise<OrgRateLimitsSnapshot> {
  return invoke<OrgRateLimitsSnapshot>(COMMANDS.get_openai_org_rate_limits);
}

export function setProviderAutoResumeAfterQuotaReset(
  providerId: string,
  enabled: boolean,
): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_auto_resume_after_quota_reset, {
    providerId,
    enabled,
  });
}

export function setProviderCookieSource(providerId: string, source: string): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_cookie_source, { providerId, source });
}

export function setProviderBrowser(providerId: string, browser: string): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_browser, { providerId, browser });
}

export function setProviderRegion(providerId: string, region: string): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_region, { providerId, region });
}

export function getProviderWorkspaceId(providerId: string): Promise<string | null> {
  return invoke<string | null>(COMMANDS.get_provider_workspace_id, { providerId });
}

export function setProviderWorkspaceId(
  providerId: string,
  workspaceId: string,
): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_workspace_id, { providerId, workspaceId });
}

export function setProviderGatewayUrl(
  providerId: string,
  gatewayUrl: string,
): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_gateway_url, { providerId, gatewayUrl });
}

export function getProviderGatewayUrl(providerId: string): Promise<string> {
  return invoke<string>(COMMANDS.get_provider_gateway_url, { providerId });
}

export function getProviderAzureApiVersion(providerId: string): Promise<string | null> {
  return invoke<string | null>(COMMANDS.get_provider_azure_api_version, { providerId });
}

export function setProviderAzureApiVersion(
  providerId: string,
  apiVersion: string,
): Promise<void> {
  return invoke<void>(COMMANDS.set_provider_azure_api_version, { providerId, apiVersion });
}

// ── Phase 6d — credential detection ──────────────────────────────────

export function openPath(path: string): Promise<void> {
  return invoke<void>(COMMANDS.open_path, { path });
}

export function getGeminiCliSignedIn(): Promise<
  import("../types/bridge").GeminiCliStatus
> {
  return invoke(COMMANDS.get_gemini_cli_signed_in);
}

export function getVertexAiStatus(): Promise<
  import("../types/bridge").VertexAiStatus
> {
  return invoke(COMMANDS.get_vertexai_status);
}

export function listJetbrainsDetectedIdes(): Promise<
  import("../types/bridge").JetbrainsIde[]
> {
  return invoke(COMMANDS.list_jetbrains_detected_ides);
}

export function setJetbrainsIdePath(path: string): Promise<void> {
  return invoke<void>(COMMANDS.set_jetbrains_ide_path, { path });
}

export function getKiroStatus(): Promise<
  import("../types/bridge").KiroStatus
> {
  return invoke(COMMANDS.get_kiro_status);
}

// ── Phase 7 — global shortcut capture + notification preview ──────────

export function registerGlobalShortcut(accelerator: string): Promise<void> {
  return invoke<void>(COMMANDS.register_global_shortcut, { accelerator });
}

export function unregisterGlobalShortcut(): Promise<void> {
  return invoke<void>(COMMANDS.unregister_global_shortcut);
}

export function playNotificationSound(event: NotificationSoundEvent): Promise<void> {
  return invoke<void>(COMMANDS.play_notification_sound, { event });
}

export function reanchorTrayPanel(): Promise<void> {
  return invoke<void>(COMMANDS.reanchor_tray_panel);
}

/** Forget where the user dragged the tray panel and anchor it to the tray again. */
export function resetFlyoutPosition(): Promise<void> {
  return invoke<void>(COMMANDS.reset_flyout_position);
}

/**
 * Show the tray panel after its first layout pass. The shell applies the
 * panel's native fill and DWM border for `dark` before it shows the window.
 */
export function revealTrayPanelWindow(dark: boolean): Promise<void> {
  return invoke<void>(COMMANDS.reveal_tray_panel_window, { dark });
}

/**
 * Match the tray panel's native window fill and DWM border to its resolved
 * theme. The shell only acts for the flyout window.
 */
export function setTrayPanelTheme(dark: boolean): Promise<void> {
  return invoke<void>(COMMANDS.set_tray_panel_theme, { dark });
}

export function getSystemAccentColor(): Promise<string | null> {
  return invoke<string | null>(COMMANDS.get_system_accent_color);
}

/** The Windows app-theme setting; the native windows are pinned Dark, so the webview cannot read it. */
export function getSystemTheme(): Promise<"light" | "dark"> {
  return invoke<"light" | "dark">(COMMANDS.get_system_theme);
}

export function quitApp(): Promise<void> {
  return invoke<void>(COMMANDS.quit_app);
}

// ── Codex multi-account (ADR 0003) ───────────────────────────────────

export function codexAccountAdd(): Promise<CodexAccount> {
  return invoke<CodexAccount>(COMMANDS.codex_account_add);
}

export function codexAccountReauthenticate(id?: string): Promise<CodexAccount> {
  return invoke<CodexAccount>(COMMANDS.codex_account_reauthenticate, id ? { id } : undefined);
}

export function codexAccountRemove(id: string): Promise<void> {
  return invoke<void>(COMMANDS.codex_account_remove, { id });
}

export function codexAccountSwitch(id: string): Promise<CodexSwitchResult> {
  return invoke<CodexSwitchResult>(COMMANDS.codex_account_switch, { id });
}

export function codexAccountFetch(
  id: string,
): Promise<CodexAccountUsageSnapshot> {
  return invoke<CodexAccountUsageSnapshot>(COMMANDS.codex_account_fetch, { id });
}

export function codexAccountRestartDesktop(
  switchId: string,
): Promise<void> {
  return invoke<void>(COMMANDS.codex_account_restart_desktop, {
    switchId,
  });
}

export function getCodexAccountsState(): Promise<CodexAccountsStateBridge> {
  return invoke<CodexAccountsStateBridge>(COMMANDS.get_codex_accounts_state);
}

export function getSafeDiagnostics(): Promise<string> {
  return invoke<string>(COMMANDS.get_safe_diagnostics);
}
