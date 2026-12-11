import type { ClaudeSwapAccountSource } from "./codexAccounts";
import type { BootstrapState as BootstrapStateWire } from "../generated/BootstrapState";
import type { CurrentSurfaceState as CurrentSurfaceStateWire } from "../generated/CurrentSurfaceState";
import type { DeepSeekPricingStatus as DeepSeekPricingStatusWire } from "../generated/DeepSeekPricingStatus";
import type { HttpServerConfig as HttpServerConfigWire } from "../generated/HttpServerConfig";
import type { HttpServerSnapshot as HttpServerSnapshotWire } from "../generated/HttpServerSnapshot";
import type { LanguageOption as LanguageOptionWire } from "../generated/LanguageOption";
import type { ProviderServiceStatus as ProviderServiceStatusWire } from "../generated/ProviderServiceStatus";
import type { ProviderStatusEntry as ProviderStatusEntryWire } from "../generated/ProviderStatusEntry";
import type { SettingsSnapshot as SettingsSnapshotWire } from "../generated/SettingsSnapshot";
import type { SettingsUpdate as SettingsUpdateWire } from "../generated/SettingsUpdate";
import type { SurfaceMode } from "../generated/SurfaceMode";
import type { SurfaceTarget as SurfaceTargetWire } from "../generated/SurfaceTarget";
import type { CostEstimate } from "../generated/CostEstimate";
import type { CodexTurnPerformanceDetails } from "../generated/CodexTurnPerformanceDetails";
import type { CodexTurnPerformanceGroup } from "../generated/CodexTurnPerformanceGroup";
import type { CodexTurnPerformanceSummary } from "../generated/CodexTurnPerformanceSummary";
import type { DailyPoint } from "../generated/DailyPoint";
import type { ProjectUsage } from "../generated/ProjectUsage";
import type { PromotionStateSafe } from "../generated/PromotionStateSafe";
import type { SessionDetailCheckpoint } from "../generated/SessionDetailCheckpoint";
import type { SessionUsage } from "../generated/SessionUsage";
import type { SourceStatus } from "../generated/SourceStatus";
import type { UsageTotals } from "../generated/UsageTotals";

// Surface targets, persisted settings, spend reports and bootstrap DTOs.
// Generated from Rust by ts-rs. Rust sends the persisted settings enums as
// plain strings; the `*Wire` types are that raw shape, and `lib/settingsWire.ts`
// narrows them once where they enter the frontend (`lib/tauri.ts`).

export type {
  BootstrapStateWire,
  CurrentSurfaceStateWire,
  DeepSeekPricingStatusWire,
  HttpServerConfigWire,
  HttpServerSnapshotWire,
  LanguageOptionWire,
  ProviderServiceStatusWire,
  ProviderStatusEntryWire,
  SettingsSnapshotWire,
  SettingsUpdateWire,
  SurfaceTargetWire,
};

export type { SurfaceMode } from "../generated/SurfaceMode";
export type { NotificationSoundTheme } from "../generated/NotificationSoundTheme";
export type { NotificationSoundEvent } from "../generated/NotificationSoundEvent";
export type { NotificationSoundPaths } from "../generated/NotificationSoundPaths";
export type { MenuBarIconStyle } from "../generated/MenuBarIconStyle";
export type { WorkdayTickStyle } from "../generated/WorkdayTickStyle";
export type { TrayVisibilitySupport } from "../generated/TrayVisibilitySupport";
export type { TrayVisibilityStatusDto } from "../generated/TrayVisibilityStatusDto";
export type { AgentSession } from "../generated/AgentSession";
export type { AgentSessionHostResult } from "../generated/AgentSessionHostResult";
export type { AgentSessionDiscoveryResult } from "../generated/AgentSessionDiscoveryResult";
export type { SessionFocusResult } from "../generated/SessionFocusResult";
export type { ProviderCatalogEntry } from "../generated/ProviderCatalogEntry";
export type { ProviderSummary } from "../generated/ProviderSummary";
export type { CurrencyRatesSnapshot } from "../generated/CurrencyRatesSnapshot";
export type { QuotaWarningWindow } from "../generated/QuotaWarningWindow";
export type { ProviderQuotaWarnings } from "../generated/ProviderQuotaWarnings";
export type { UsageSpendDailyPoint } from "../generated/UsageSpendDailyPoint";
export type { UsageSpendRow } from "../generated/UsageSpendRow";
export type { LocalCostEstimate } from "../generated/LocalCostEstimate";
export type { UsageSpendSummary } from "../generated/UsageSpendSummary";
export type { TokenActivityDay } from "../generated/TokenActivityDay";
export type { TokenActivitySource } from "../generated/TokenActivitySource";
export type { SpendTrendSource } from "../generated/SpendTrendSource";
export type { SpendTrendDailyPoint } from "../generated/SpendTrendDailyPoint";
export type { SpendTrendHourlyPoint } from "../generated/SpendTrendHourlyPoint";
export type { SpendTrendHourSlot } from "../generated/SpendTrendHourSlot";
export type { SpendTrendHourlyDay } from "../generated/SpendTrendHourlyDay";
export type { SpendTrend } from "../generated/SpendTrend";
export type { CostProvenance } from "../generated/CostProvenance";
export type { CostCoverageCounts } from "../generated/CostCoverageCounts";
export type { SpendTokenMix } from "../generated/SpendTokenMix";
export type { SpendModelRow } from "../generated/SpendModelRow";
export type { SpendModelCurrencyGroup } from "../generated/SpendModelCurrencyGroup";
export type { SpendModelRankingRow } from "../generated/SpendModelRankingRow";
export type { SpendModelShareBasis } from "../generated/SpendModelShareBasis";
export type { SpendDailyPoint } from "../generated/SpendDailyPoint";
export type { SpendActivityCell } from "../generated/SpendActivityCell";
export type { ImportedSpendSource } from "../generated/ImportedSpendSource";
export type { CodexToolOperationKind } from "../generated/CodexToolOperationKind";
export type { CodexToolOperationOutcome } from "../generated/CodexToolOperationOutcome";
export type { CodexToolOperationTiming } from "../generated/CodexToolOperationTiming";
export type { CodexToolOperation } from "../generated/CodexToolOperation";
export type { CodexSessionToolActivity } from "../generated/CodexSessionToolActivity";
export type { CodexSessionRequest } from "../generated/CodexSessionRequest";
export type { CodexSessionTurn } from "../generated/CodexSessionTurn";
export type { CodexSessionDetails } from "../generated/CodexSessionDetails";
export type { CodexLocalProjectUsageSnapshot } from "../generated/CodexLocalProjectUsageSnapshot";
export type { SpendContract } from "../generated/SpendContract";
export type { HttpServerValidationError } from "../generated/HttpServerValidationError";
export type { HttpServerStatus } from "../generated/HttpServerStatus";

// Frontend names for generated types that Rust names differently.
export type TrayVisibilityState = PromotionStateSafe;
export type CodexWorkspacesSourceStatus = SourceStatus;
export type CodexWorkspacesUsageTotals = UsageTotals;
export type CodexWorkspacesCostEstimate = CostEstimate;
export type CodexWorkspacesDailyPoint = DailyPoint;
export type CodexWorkspacesTurnPerformanceGroup = CodexTurnPerformanceGroup;
export type CodexWorkspacesTurnPerformanceDetails = CodexTurnPerformanceDetails;
export type CodexWorkspacesTurnPerformance = CodexTurnPerformanceSummary;
export type CodexWorkspacesSessionUsage = SessionUsage;
export type CodexSessionDetailCheckpoint = SessionDetailCheckpoint;
export type CodexWorkspacesProjectUsage = ProjectUsage;

// ── Frontend-only unions (Rust sends these as strings) ───────────────

export type VisibleSurfaceMode = Exclude<SurfaceMode, "hidden">;
export type SettingsTabId =
  | "general"
  | "providers"
  | "notifications"
  | "menuBar"
  | "menu"
  | "usageSpend"
  | "advanced"
  | "hooks"
  | "about";

export type TrayIconMode = "single" | "perProvider" | "stacked";

export type MetricPreference =
  | "automatic"
  | "session"
  | "weekly"
  | "model"
  | "tertiary"
  | "credits"
  | "extraUsage"
  | "monthlyPlan"
  | "average"
  | "tokensPerMinute"
  /** A provider-declared named extra allowance, by extra rate window id (upstream 0.73.0 #4269). */
  | `extra:${string}`;

export type Language =
  | "english"
  | "chinese"
  | "chinesetraditional"
  | "japanese"
  | "korean"
  | "spanish"
  | "portuguesebrazil"
  | "russian"
  | "turkish"
  | "ukrainian";

export type LowPowerModePreference = "off" | "on" | "automatic";

export type UpdateChannel = "stable" | "beta";

export type ThemePreference = "auto" | "light" | "dark";

/** Tray panel look: `modern` or the earlier `classic` layout. */
export type TrayPanelStyle = "classic" | "modern";

export type MenuBarDisplayMode = "minimal" | "compact" | "detailed";
export type OverviewLayout = "detailed" | "compact";

/** How cost is rendered on provider MenuCards (#2976). */
export type CostSummaryDisplayStyle = "compact" | "detailed" | "hidden";
export type FloatBarOrientation = "horizontal" | "vertical";
export type FloatBarStyle = "floating" | "taskbar";

export type DeepSeekPricingPeriod = "standard" | "peak" | "offPeak";

/** Upstream `ProviderStatusIndicator` raw values; `none` is operational. */
export type ServiceStatusIndicator =
  | "none"
  | "minor"
  | "major"
  | "critical"
  | "maintenance"
  | "unknown";

export type HttpServerIdentity = "redacted" | "full";

export type TrayPanelSurfaceTarget = { kind: "summary" };
export type PopOutSurfaceTarget =
  | { kind: "dashboard" }
  | { kind: "provider"; providerId: string };
/** `tab` is a settings tab id, or `providers:<id>` for one provider's pane. */
export type SettingsSurfaceTarget = {
  kind: "settings";
  tab: SettingsTabId | `providers:${string}`;
};

/** `SurfaceTargetWire` with the settings tab narrowed. */
export type SurfaceTarget =
  | TrayPanelSurfaceTarget
  | PopOutSurfaceTarget
  | SettingsSurfaceTarget;

export type SurfaceTargetForMode<M extends VisibleSurfaceMode> =
  M extends "trayPanel"
    ? TrayPanelSurfaceTarget
    : M extends "popOut"
      ? PopOutSurfaceTarget
      : SettingsSurfaceTarget;

/** Stable rejection codes of get_codex_session_details. */
export type CodexSessionDetailError = "unavailable" | "sourceChanged" | "limitExceeded";

// ── Narrowed wire types ──────────────────────────────────────────────

/** The wire types with their string fields narrowed to the unions above. */
type Narrow<Wire, Narrowed> = Omit<Wire, keyof Narrowed> & Narrowed;

export type LanguageOption = Narrow<LanguageOptionWire, { value: Language }>;

export type DeepSeekPricingStatus = Narrow<DeepSeekPricingStatusWire, { period: DeepSeekPricingPeriod }>;

export type CurrentSurfaceState = Narrow<
  CurrentSurfaceStateWire,
  { mode: SurfaceMode; target: SurfaceTarget }
>;

export type ProviderServiceStatus = Narrow<
  ProviderServiceStatusWire,
  { indicator: ServiceStatusIndicator }
>;

export type ProviderStatusEntry = Narrow<
  ProviderStatusEntryWire,
  { status: ProviderServiceStatus | null }
>;

/** The persisted settings enums Rust sends as strings. */
interface NarrowedSettings {
  lowPowerModePreference: LowPowerModePreference;
  trayIconMode: TrayIconMode;
  menuBarDisplayMode: MenuBarDisplayMode;
  overviewLayout: OverviewLayout;
  updateChannel: UpdateChannel;
  uiLanguage: Language;
  theme: ThemePreference;
  trayPanelStyle: TrayPanelStyle;
  providerMetrics: Record<string, MetricPreference>;
  floatBarOrientation: FloatBarOrientation;
  floatBarStyle: FloatBarStyle;
  costSummaryDisplayStyle: CostSummaryDisplayStyle;
}

export type SettingsSnapshot = Narrow<SettingsSnapshotWire, NarrowedSettings>;

/** Partial settings object — only include fields you want to change. */
export type SettingsUpdate = Narrow<
  SettingsUpdateWire,
  Partial<NarrowedSettings> & {
    claudeSwapSource?: ClaudeSwapAccountSource;
    /**
     * Frontend-only: Rust's `SettingsUpdate` has no such field, so serde drops
     * it and the returned snapshot keeps the saved colors.
     */
    providerAccentColors?: Record<string, string | null>;
  }
>;

export type BootstrapState = Narrow<BootstrapStateWire, { settings: SettingsSnapshot }>;

export type HttpServerConfig = Narrow<HttpServerConfigWire, { identity: HttpServerIdentity }>;

export type HttpServerSnapshot = Narrow<HttpServerSnapshotWire, { config: HttpServerConfig }>;

// Compile-time drift checks: every narrowed key must exist on its wire type
// with a compatible shape, so a typo or a Rust rename fails tsc here.
type AssertAssignable<Narrowed extends Wire, Wire> = Narrowed;
export type _SettingsWireChecks = [
  AssertAssignable<SettingsSnapshot, SettingsSnapshotWire>,
  AssertAssignable<Omit<SettingsUpdate, "providerAccentColors">, SettingsUpdateWire>,
  AssertAssignable<NarrowedSettings, Pick<SettingsSnapshotWire, keyof NarrowedSettings>>,
  AssertAssignable<Partial<NarrowedSettings>, Pick<SettingsUpdateWire, keyof NarrowedSettings>>,
  // `claudeSwapSource` is narrowed on SettingsUpdate alone: pin its wire key and `string` type.
  AssertAssignable<Required<Pick<SettingsUpdateWire, "claudeSwapSource">>, { claudeSwapSource: string }>,
  AssertAssignable<{ claudeSwapSource: string }, Required<Pick<SettingsUpdateWire, "claudeSwapSource">>>,
  AssertAssignable<LanguageOption, LanguageOptionWire>,
  AssertAssignable<DeepSeekPricingStatus, DeepSeekPricingStatusWire>,
  AssertAssignable<CurrentSurfaceState, CurrentSurfaceStateWire>,
  AssertAssignable<ProviderStatusEntry, ProviderStatusEntryWire>,
  AssertAssignable<BootstrapState, BootstrapStateWire>,
  AssertAssignable<HttpServerSnapshot, HttpServerSnapshotWire>,
];
