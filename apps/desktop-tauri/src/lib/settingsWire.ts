import type {
  BootstrapState,
  BootstrapStateWire,
  CostSummaryDisplayStyle,
  CurrentSurfaceState,
  CurrentSurfaceStateWire,
  DeepSeekPricingPeriod,
  DeepSeekPricingStatus,
  DeepSeekPricingStatusWire,
  FloatBarOrientation,
  FloatBarStyle,
  HttpServerIdentity,
  HttpServerSnapshot,
  HttpServerSnapshotWire,
  Language,
  LanguageOption,
  LanguageOptionWire,
  LowPowerModePreference,
  MenuBarDisplayMode,
  MetricPreference,
  OverviewLayout,
  ProviderStatusEntry,
  ProviderStatusEntryWire,
  ServiceStatusIndicator,
  SettingsSnapshot,
  SettingsSnapshotWire,
  SettingsSurfaceTarget,
  SettingsTabId,
  SurfaceMode,
  SurfaceTarget,
  SurfaceTargetWire,
  ThemePreference,
  TrayIconMode,
  TrayPanelStyle,
  UpdateChannel,
} from "../types/bridge";

// Rust sends the persisted settings enums as plain strings. These guards
// narrow them once, where the payload enters the frontend (`lib/tauri.ts`).
// Each unknown value falls back to the Rust default, so a newer shell or a
// hand-edited settings file can't put the UI into an undefined state.

function allowList<T extends string>(values: Record<T, true>): (value: unknown) => value is T {
  return (value): value is T =>
    typeof value === "string" && Object.prototype.hasOwnProperty.call(values, value);
}

function narrow<T extends string>(is: (value: unknown) => value is T, value: unknown, fallback: T): T {
  return is(value) ? value : fallback;
}

export const isLowPowerModePreference = allowList<LowPowerModePreference>({
  off: true,
  on: true,
  automatic: true,
});
export const isTrayIconMode = allowList<TrayIconMode>({ single: true, perProvider: true, stacked: true });
export const isMenuBarDisplayMode = allowList<MenuBarDisplayMode>({
  minimal: true,
  compact: true,
  detailed: true,
});
export const isOverviewLayout = allowList<OverviewLayout>({
  detailed: true,
  compact: true,
  minimal: true,
});
export const isUpdateChannel = allowList<UpdateChannel>({ stable: true, beta: true });
export const isLanguage = allowList<Language>({
  english: true,
  chinese: true,
  chinesetraditional: true,
  japanese: true,
  korean: true,
  spanish: true,
  portuguesebrazil: true,
  russian: true,
  turkish: true,
  ukrainian: true,
  czech: true,
});
export const isThemePreference = allowList<ThemePreference>({ auto: true, light: true, dark: true });
export const isTrayPanelStyle = allowList<TrayPanelStyle>({ classic: true, modern: true });
export const isFloatBarOrientation = allowList<FloatBarOrientation>({ horizontal: true, vertical: true });
export const isFloatBarStyle = allowList<FloatBarStyle>({ floating: true, taskbar: true });
export const isCostSummaryDisplayStyle = allowList<CostSummaryDisplayStyle>({
  compact: true,
  detailed: true,
  hidden: true,
});
export const isDeepSeekPricingPeriod = allowList<DeepSeekPricingPeriod>({
  standard: true,
  peak: true,
  offPeak: true,
});
export const isServiceStatusIndicator = allowList<ServiceStatusIndicator>({
  none: true,
  minor: true,
  major: true,
  critical: true,
  maintenance: true,
  unknown: true,
});
export const isHttpServerIdentity = allowList<HttpServerIdentity>({ redacted: true, full: true });
export const isSurfaceMode = allowList<SurfaceMode>({
  hidden: true,
  trayPanel: true,
  popOut: true,
  settings: true,
});
export const isSettingsTabId = allowList<SettingsTabId>({
  general: true,
  providers: true,
  notifications: true,
  menuBar: true,
  menu: true,
  usageSpend: true,
  advanced: true,
  hooks: true,
  about: true,
});

const isStandardMetric = allowList<Exclude<MetricPreference, `extra:${string}`>>({
  automatic: true,
  session: true,
  weekly: true,
  model: true,
  tertiary: true,
  credits: true,
  extraUsage: true,
  monthlyPlan: true,
  average: true,
  tokensPerMinute: true,
});

const NAMED_EXTRA_PREFIX = "extra:";
const PROVIDER_TAB_PREFIX = "providers:";

/** A standard metric key, or `extra:<window id>` for a named extra allowance. */
export function isMetricPreference(value: unknown): value is MetricPreference {
  if (isStandardMetric(value)) return true;
  return (
    typeof value === "string" &&
    value.startsWith(NAMED_EXTRA_PREFIX) &&
    value.slice(NAMED_EXTRA_PREFIX.length).trim() !== ""
  );
}

/** A settings tab id, or `providers:<id>` for one provider's pane. */
export function isSettingsTab(value: unknown): value is SettingsSurfaceTarget["tab"] {
  if (isSettingsTabId(value)) return true;
  return (
    typeof value === "string" &&
    value.startsWith(PROVIDER_TAB_PREFIX) &&
    value.length > PROVIDER_TAB_PREFIX.length
  );
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function toProviderMetrics(metrics: Record<string, string>): Record<string, MetricPreference> {
  if (!isObject(metrics)) return metrics;
  return Object.fromEntries(
    Object.entries(metrics).map(([id, metric]) => [id, narrow(isMetricPreference, metric, "automatic")]),
  );
}

/** Narrow a settings snapshot; unknown enum values take the Rust default. */
export function toSettingsSnapshot(wire: SettingsSnapshotWire): SettingsSnapshot {
  if (!isObject(wire)) return wire;
  return {
    ...wire,
    lowPowerModePreference: narrow(isLowPowerModePreference, wire.lowPowerModePreference, "off"),
    trayIconMode: narrow(isTrayIconMode, wire.trayIconMode, "single"),
    menuBarDisplayMode: narrow(isMenuBarDisplayMode, wire.menuBarDisplayMode, "detailed"),
    overviewLayout: narrow(isOverviewLayout, wire.overviewLayout, "detailed"),
    updateChannel: narrow(isUpdateChannel, wire.updateChannel, "stable"),
    uiLanguage: narrow(isLanguage, wire.uiLanguage, "english"),
    theme: narrow(isThemePreference, wire.theme, "auto"),
    trayPanelStyle: narrow(isTrayPanelStyle, wire.trayPanelStyle, "modern"),
    providerMetrics: toProviderMetrics(wire.providerMetrics),
    floatBarOrientation: narrow(isFloatBarOrientation, wire.floatBarOrientation, "horizontal"),
    floatBarStyle: narrow(isFloatBarStyle, wire.floatBarStyle, "floating"),
    costSummaryDisplayStyle: narrow(isCostSummaryDisplayStyle, wire.costSummaryDisplayStyle, "compact"),
  };
}

export function toBootstrapState(wire: BootstrapStateWire): BootstrapState {
  if (!isObject(wire)) return wire;
  return { ...wire, settings: toSettingsSnapshot(wire.settings) };
}

/** An unknown settings tab opens General, like the Settings window itself. */
export function toSurfaceTarget(wire: SurfaceTargetWire): SurfaceTarget {
  if (!isObject(wire) || wire.kind !== "settings") return wire as SurfaceTarget;
  return { ...wire, tab: narrow(isSettingsTab, wire.tab, "general") };
}

export function toCurrentSurfaceState(wire: CurrentSurfaceStateWire): CurrentSurfaceState {
  if (!isObject(wire)) return wire;
  return {
    ...wire,
    mode: narrow(isSurfaceMode, wire.mode, "hidden"),
    target: toSurfaceTarget(wire.target),
  };
}

/** Unknown languages are dropped from the picker rather than shown twice. */
export function toLanguageOptions(wire: LanguageOptionWire[]): LanguageOption[] {
  if (!Array.isArray(wire)) return wire;
  return wire.filter((option): option is LanguageOption => isLanguage(option?.value));
}

export function toDeepSeekPricingStatus(
  wire: DeepSeekPricingStatusWire | null,
): DeepSeekPricingStatus | null {
  if (!isObject(wire)) return wire;
  return { ...wire, period: narrow(isDeepSeekPricingPeriod, wire.period, "standard") };
}

/** An unknown indicator reads as `unknown` (no outage claim). */
export function toProviderStatusEntries(wire: ProviderStatusEntryWire[]): ProviderStatusEntry[] {
  if (!Array.isArray(wire)) return wire;
  return wire.map((entry) =>
    isObject(entry) && isObject(entry.status)
      ? {
          ...entry,
          status: {
            ...entry.status,
            indicator: narrow(isServiceStatusIndicator, entry.status.indicator, "unknown"),
          },
        }
      : (entry as ProviderStatusEntry),
  );
}

/** An unknown identity mode reads as `redacted`, the safer default. */
export function toHttpServerSnapshot(wire: HttpServerSnapshotWire): HttpServerSnapshot {
  if (!isObject(wire) || !isObject(wire.config)) return wire as HttpServerSnapshot;
  return {
    ...wire,
    config: { ...wire.config, identity: narrow(isHttpServerIdentity, wire.config.identity, "redacted") },
  };
}
