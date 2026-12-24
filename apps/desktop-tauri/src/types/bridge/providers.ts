import type { AccountUsageEntry } from "../generated/AccountUsageEntry";
import type { AccountUsageWindow } from "../generated/AccountUsageWindow";
import type { ClaudeSwapOverviewAccount } from "../generated/ClaudeSwapOverviewAccount";
import type { UpdateStatePayload } from "../generated/UpdateStatePayload";
import type { Language } from "./settings";

// ── Provider, account and app bridge types ──────────────────────────
// Generated from Rust by ts-rs; the CI drift gate keeps them in sync.

export type { ApiKeyInfoBridge } from "../generated/ApiKeyInfoBridge";
export type { ApiKeyProviderInfoBridge } from "../generated/ApiKeyProviderInfoBridge";
export type { AppInfoBridge } from "../generated/AppInfoBridge";
export type { ClaudeSwapOverviewAccountsBridge } from "../generated/ClaudeSwapOverviewAccountsBridge";
export type { CookieInfoBridge } from "../generated/CookieInfoBridge";
export type { CookieSourceOption } from "../generated/CookieSourceOption";
export type { DailyCostPoint } from "../generated/DailyCostPoint";
export type { DailyTokenPoint } from "../generated/DailyTokenPoint";
export type { DailyUsageBreakdown } from "../generated/DailyUsageBreakdown";
export type { DetectedBrowserBridge } from "../generated/DetectedBrowserBridge";
export type { ErrorReportingConfigBridge } from "../generated/ErrorReportingConfigBridge";
export type { GeminiCliStatus } from "../generated/GeminiCliStatus";
export type { JetbrainsIde } from "../generated/JetbrainsIde";
export type { KiroStatus } from "../generated/KiroStatus";
export type { LocaleStrings } from "../generated/LocaleStrings";
export type { NamedExtraMetricOption } from "../generated/NamedExtraMetricOption";
export type { ProviderAccountUsageBridge } from "../generated/ProviderAccountUsageBridge";
export type { ProviderBrowserChoice } from "../generated/ProviderBrowserChoice";
export type { ProviderChartData } from "../generated/ProviderChartData";
export type { ProviderDetail } from "../generated/ProviderDetail";
export type { PaceBudgetSnapshot } from "../generated/PaceBudgetSnapshot";
export type { PaceChartSnapshot } from "../generated/PaceChartSnapshot";
export type { WindowPaceDetail } from "../generated/WindowPaceDetail";
export type { ProviderLocalUsageSummary } from "../generated/ProviderLocalUsageSummary";
export type { ProviderTokenAccountsBridge } from "../generated/ProviderTokenAccountsBridge";
export type { QuotaWindowHistoryBridge } from "../generated/QuotaWindowHistoryBridge";
export type { QuotaWindowHistoryPoint } from "../generated/QuotaWindowHistoryPoint";
export type { RegionOption } from "../generated/RegionOption";
export type { ServiceUsagePoint } from "../generated/ServiceUsagePoint";
export type { TokenAccountBridge } from "../generated/TokenAccountBridge";
export type { TokenAccountSupportBridge } from "../generated/TokenAccountSupportBridge";
export type { UpdateStatePayload } from "../generated/UpdateStatePayload";
export type { VertexAiStatus } from "../generated/VertexAiStatus";
export type { WorkAreaRect } from "../generated/WorkAreaRect";

/** One rate window of a saved token account's last successful fetch. */
export type AccountUsageWindowBridge = AccountUsageWindow;

/** A saved token account's last successful usage. Holds no identity, plan or error. */
export type AccountUsageEntryBridge = AccountUsageEntry;

/**
 * One claude-swap or tcr pool account for Overview rows. `label` is the unmasked
 * label; the frontend shows `Account <slot>` instead while personal info is hidden.
 */
export type ClaudeSwapOverviewAccountBridge = ClaudeSwapOverviewAccount;

// ── Frontend-only narrowings of generated string fields ─────────────

/** Values Rust sends in `UpdateStatePayload.status` (a plain string on the wire). */
export type UpdateStatus =
  | "idle"
  | "checking"
  | "available"
  | "downloading"
  | "ready"
  | "error";

/** `UpdateStatePayload` after `toUpdateState` has narrowed its status. */
export type UpdateState = Omit<UpdateStatePayload, "status"> & { status: UpdateStatus };

/** Payload emitted for `locale-changed`: the persisted language label. */
export type LocaleChangedPayload = Language;
