import { weeklyLane } from "../components/providerGridUtils";
import type { LocaleKey } from "../i18n/keys";
import type { MetricPreference, RateWindowSnapshot } from "../types/bridge";
import { metricResetShortText, metricResetText, quotaPercentText } from "./metricRowModel";
import { accountMetricWindow, type OverviewEntry } from "./overviewAccountRows";
import { hideEmailsInText } from "./personalInfo";
import { localizeProviderText } from "./providerText";

type Translate = (key: LocaleKey) => string;

const HOUR_MS = 60 * 60 * 1000;

/** Shown for a value the provider did not report. */
const NO_VALUE = "—";

/** How close a reset is. It colors the row's dot and says nothing about usage. */
export type ResetProximity = "within24h" | "within48h" | "later" | "unknown";

export interface MinimalOverviewRow {
  key: string;
  providerId: string;
  name: string;
  /** Percent or balance on its own, for example "80%". */
  value: string;
  /** Reset time without its "Resets" wording, for example "Sun 2:10 PM". */
  reset: string;
  proximity: ResetProximity;
  /** The whole row as a sentence, for the tooltip and screen readers. */
  description: string;
}

export interface MinimalOverviewOptions {
  showAsUsed: boolean;
  resetTimeRelative: boolean;
  /** Countdown + Clock time: shows both and wins over `resetTimeRelative`. */
  resetTimeShowBoth: boolean;
  hidePersonalInfo: boolean;
  providerMetrics: Readonly<Record<string, MetricPreference>>;
  now: number;
}

export function resetProximity(resetsAt: number, now: number): ResetProximity {
  const remaining = resetsAt - now;
  if (!(remaining > 0)) return "unknown";
  if (remaining <= 24 * HOUR_MS) return "within24h";
  return remaining <= 48 * HOUR_MS ? "within48h" : "later";
}

/**
 * The one quota a row shows. A metric chosen in the provider's settings wins,
 * as resolved by the backend (`selectedMetric`). Automatic means the weekly
 * quota here, because this layout is for planning around resets, and falls back
 * to the backend's Automatic pick for providers without one. Null means an
 * account has no reading for the chosen metric.
 */
export function minimalOverviewWindow(
  entry: OverviewEntry,
  metric: MetricPreference,
): RateWindowSnapshot | null {
  const { provider } = entry;
  if (entry.accountId === null) {
    if (metric !== "automatic") return provider.selectedMetric;
  } else if (metric !== "automatic" && metric !== "tokensPerMinute") {
    // Tokens per minute is a rate, not a quota, so it keeps the Automatic one.
    return accountMetricWindow(entry, metric);
  }
  const weekly = weeklyLane(provider);
  return weekly && !weekly.isInformational ? weekly : provider.selectedMetric;
}

/** One row per Overview entry, soonest reset first; unknown resets keep their order at the end. */
export function minimalOverviewRows(
  entries: readonly OverviewEntry[],
  options: MinimalOverviewOptions,
  t: Translate,
): MinimalOverviewRow[] {
  return entries
    .map((entry) => {
      const { provider } = entry;
      const metric = options.providerMetrics[provider.providerId] ?? "automatic";
      return minimalOverviewRow(entry, minimalOverviewWindow(entry, metric), options, t);
    })
    .sort((a, b) => a.sortKey - b.sortKey)
    .map(({ row }) => row);
}

function minimalOverviewRow(
  { key, provider, accountId }: OverviewEntry,
  window: RateWindowSnapshot | null,
  { showAsUsed, resetTimeRelative, resetTimeShowBoth, hidePersonalInfo, now }: MinimalOverviewOptions,
  t: Translate,
): { row: MinimalOverviewRow; sortKey: number } {
  const resetsAt = window?.resetsAt ? Date.parse(window.resetsAt) : Number.NaN;
  // A passed reset means the reading is from the previous window.
  const isStale = resetsAt <= now;
  // The backend clears the error while it keeps the last reading through a brief
  // failure, so an error here is one to show even if a reading came with it.
  const { error } = provider;
  const failed = error !== null;
  const reading =
    failed || isStale || window?.isInformational || window?.isPlaceholder ? null : window;
  const balance = failed ? null : localizeProviderText(provider.balanceText?.trim(), t) || null;
  const proximity = reading ? resetProximity(resetsAt, now) : "unknown";

  const percent = reading ? quotaPercentText(reading, showAsUsed) : null;
  const estimate = provider.quotaEstimated ? "~" : "";
  const value = balance ?? (percent === null ? NO_VALUE : `${estimate}${percent}`);
  const spokenValue =
    balance ??
    (percent === null
      ? null
      : `${estimate}${percent} ${t(showAsUsed ? "PanelUsedSuffix" : "PanelLeftSuffix")}`);

  // An account row's label is already safe to show when personal info is hidden.
  const account = accountId === null ? null : provider.accountEmail;
  const name = account ? `${provider.displayName} · ${account}` : provider.displayName;
  const details = failed
    ? [localizeProviderText(hidePersonalInfo ? hideEmailsInText(error) : error, t)]
    : [spokenValue, reading ? metricResetText(reading, resetTimeRelative, now, t, resetTimeShowBoth) : null];

  return {
    row: {
      key,
      providerId: provider.providerId,
      name,
      value,
      reset:
        proximity === "unknown"
          ? NO_VALUE
          : metricResetShortText(resetsAt, resetTimeRelative, now, t, resetTimeShowBoth),
      proximity,
      description: [name, ...details].filter(Boolean).join(", "),
    },
    sortKey: proximity === "unknown" ? Number.MAX_SAFE_INTEGER : resetsAt,
  };
}
