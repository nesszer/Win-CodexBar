import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type MouseEvent,
} from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { useFormattedResetTime } from "../hooks/useFormattedResetTime";
import { useTauriEvent } from "../hooks/useTauriEvent";
import { useCurrency } from "../hooks/CurrencyProvider";
import { useLocale } from "../hooks/useLocale";
import { useProviders } from "../hooks/useProviders";
import {
  getProviderLocalUsageSummary,
  getSettingsSnapshot,
  refreshProvidersIfStale,
} from "../lib/tauri";
import { ProviderIcon } from "../components/providers/ProviderIcon";
import { brandColorOnDark, getProviderIcon } from "../components/providers/providerIcons";
import { costPeriodShortLabel } from "../lib/costPeriod";
import { orderProviderSnapshots } from "../lib/providerOrder";
import { describeProviderState } from "../lib/providerState";
import { resetDescriptionFallback, windowDetailText } from "../lib/usageWindows";
import { isUsageItemVisible } from "../lib/usageItemVisibility";
import { isClaudeScopedWeeklyWindowId, localizeWindowLabel } from "../lib/windowLabels";
import { localizeProviderText } from "../lib/providerText";
import {
  type MetricLane,
  quotaWarningWindowForLane,
  SESSION_MINUTES,
  WEEK_MINUTES,
} from "../lib/metricRowModel";
import { type QuotaWarningSettings, resolveQuotaWarning } from "../lib/quotaWarnings";
import type {
  BootstrapState,
  NamedRateWindowSnapshot,
  ProviderLocalUsageSummary,
  ProviderUsageSnapshot,
  RateWindowSnapshot,
} from "../types/bridge";
import { resizeFloatBar } from "./api";
import "./FloatBar.css";
import { EVENTS } from "../types/generated/bridgeNames";

function sameWindow(a: RateWindowSnapshot, b: RateWindowSnapshot): boolean {
  return (
    a.usedPercent === b.usedPercent &&
    a.windowMinutes === b.windowMinutes &&
    a.resetsAt === b.resetsAt &&
    a.resetDescription === b.resetDescription &&
    a.isExhausted === b.isExhausted &&
    a.isInformational === b.isInformational
  );
}

/**
 * The card lane the selected metric came from, so the pill tone follows the
 * same quota warning window as the card markers and the toasts (primary is
 * Session, secondary and tertiary are Weekly). `null` for a window that is not
 * one of the three lanes, such as an icon fallback extra window.
 */
function selectedMetricLane(provider: ProviderUsageSnapshot): MetricLane | null {
  const selected = provider.selectedMetric;
  if (sameWindow(selected, provider.primary)) return "primary";
  if (provider.secondary && sameWindow(selected, provider.secondary)) return "secondary";
  if (provider.tertiary && sameWindow(selected, provider.tertiary)) return "tertiary";
  return null;
}

function ResetIcon({ size }: { size: number }) {
  return (
    <svg
      className="floatbar__reset-icon-svg"
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      aria-hidden="true"
    >
      <path
        d="M12.9 7.1a5 5 0 1 0-1.2 3.9"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
      />
      <path
        d="M12.9 3.8v3.3H9.6"
        stroke="currentColor"
        strokeWidth="1.6"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}

function inlineResetTime(
  resetText: string,
  resetsAt: string | null,
  relative: boolean,
): string {
  if (relative && resetsAt) {
    const target = Date.parse(resetsAt);
    if (!Number.isNaN(target)) {
      const diffMs = target - Date.now();
      if (diffMs <= 0) return "now";

      const totalMinutes = Math.max(1, Math.floor(diffMs / 60_000));
      const days = Math.floor(totalMinutes / 1440);
      const hours = Math.floor((totalMinutes % 1440) / 60);
      const minutes = totalMinutes % 60;
      if (days > 0) return `${days}d ${hours}h`;
      if (hours > 0) return `${hours}h ${minutes}m`;
      return `${minutes}m`;
    }
  }

  const normalized = resetText.trim();
  if (/^reset(?:s|ting)?(?:\s+due)?\s*(?:now)?$/i.test(normalized)) {
    return "now";
  }
  return normalized
    .replace(/^resets?\s+in\s+/i, "")
    .replace(/^resets?\s+/i, "")
    .trim();
}

type FloatBarCostSummary = {
  key: string;
  providerId: string;
  displayName: string;
  todayCost: number | null;
  /** Cost over the selected History window. */
  periodCost: number | null;
  /** Raw History window `periodCost` covers. */
  period: string;
  /** Today's cost is a floor: the scan is partial or some requests today have no known price. */
  todayCostIsLowerBound?: boolean;
  /** The period cost is a floor: the scan is partial or some requests in the period have no known price. */
  periodCostIsLowerBound?: boolean;
};

type FloatBarCostTarget = {
  key: string;
  providerId: string;
  displayName: string;
};

function providerCostKey(provider: ProviderUsageSnapshot): string {
  return `${provider.providerId}:${provider.accountEmail ?? ""}`;
}

function hasLocalCost(summary: ProviderLocalUsageSummary | null): summary is ProviderLocalUsageSummary {
  return summary?.todayCost != null || summary?.periodCost != null;
}

function CostPill({
  summary,
  scale,
  todayLabel,
  periodLabel,
  estimateLabel,
}: {
  summary: FloatBarCostSummary;
  scale: number;
  todayLabel: string;
  periodLabel: string;
  estimateLabel: string;
}) {
  const { format } = useCurrency();
  const todayFloor = summary.todayCostIsLowerBound ? "≥" : "";
  const periodFloor = summary.periodCostIsLowerBound ? "≥" : "";
  const today = summary.todayCost == null ? null : `${todayFloor}${format(summary.todayCost, "USD")}`;
  const periodCost = summary.periodCost == null ? null : `${periodFloor}${format(summary.periodCost, "USD")}`;
  const iconSize = Math.round(10 * scale);
  const brand = getProviderIcon(summary.providerId).brandColor;
  const title = [
    today ? `${todayLabel} ${today}` : null,
    periodCost ? `${periodLabel} ${periodCost}` : null,
  ]
    .filter(Boolean)
    .join(" / ");

  return (
    <div
      className="floatbar__cost-pill"
      title={`${summary.displayName}: ${title} (${estimateLabel})`}
      data-tauri-drag-region
      style={brandStyle(brand)}
    >
      <span className="floatbar__provider-icon" data-tauri-drag-region>
        <ProviderIcon providerId={summary.providerId} size={iconSize} />
      </span>
      <span className="floatbar__cost-items" data-tauri-drag-region>
        {today && (
          <span className="floatbar__cost-item" data-tauri-drag-region>
            <span className="floatbar__cost-label" data-tauri-drag-region>
              {todayLabel}
            </span>
            <span className="floatbar__cost-value" data-tauri-drag-region>
              {today}
            </span>
          </span>
        )}
        {periodCost && (
          <span className="floatbar__cost-item" data-tauri-drag-region>
            <span className="floatbar__cost-label" data-tauri-drag-region>
              {periodLabel}
            </span>
            <span className="floatbar__cost-value" data-tauri-drag-region>
              {periodCost}
            </span>
          </span>
        )}
      </span>
      <span className="floatbar__cost-estimate" data-tauri-drag-region>
        {estimateLabel}
      </span>
    </div>
  );
}
/** Pill border variables: the brand, plus a lifted tint for near-black brands on the dark glass. */
function brandStyle(brand: string): CSSProperties {
  const onDark = brandColorOnDark(brand);
  return { "--brand": brand, ...(onDark ? { "--brand-dark": onDark } : {}) } as CSSProperties;
}

type PillTone = "ok" | "warn" | "crit";

const TONE_RANK: Record<PillTone, number> = { ok: 0, warn: 1, crit: 2 };

/** One metric shown inside a pill, with the card lane it came from. */
type PillMetric = {
  id: string;
  window: RateWindowSnapshot;
  lane: MetricLane | null;
  /** Underlying extra window ID when this metric came from `extraRateWindows`. */
  extraId?: string;
  /** Raw window title for localization in tooltips and screen readers. */
  rawLabel?: string;
};

/** Picks the most constrained visible Claude model-scoped weekly window, if any. */
function selectClaudeScopedWeekly(
  provider: ProviderUsageSnapshot,
): NamedRateWindowSnapshot | null {
  let best: NamedRateWindowSnapshot | null = null;
  for (const extra of provider.extraRateWindows) {
    if (
      extra.fallbackLane ||
      extra.window.isInformational ||
      !isClaudeScopedWeeklyWindowId(extra.id) ||
      extra.window.windowMinutes !== WEEK_MINUTES ||
      !isUsageItemVisible(provider.hiddenUsageItemIds, `extra-${extra.id}`)
    ) {
      continue;
    }
    if (
      !best ||
      (extra.window.isExhausted && !best.window.isExhausted) ||
      (extra.window.isExhausted === best.window.isExhausted &&
        extra.window.usedPercent > best.window.usedPercent)
    ) {
      best = extra;
    }
  }
  return best;
}

/** True when two windows carry the exact same valid ISO reset timestamp. */
function sameResetInstant(a: RateWindowSnapshot, b: RateWindowSnapshot): boolean {
  if (!a.resetsAt || !b.resetsAt) return false;
  const aMs = Date.parse(a.resetsAt);
  const bMs = Date.parse(b.resetsAt);
  return Number.isFinite(aMs) && Number.isFinite(bMs) && aMs === bMs;
}

/**
 * The metrics a pill shows. With "Show Session and Weekly" on, a real 5-hour
 * primary lane and a real 7-day secondary lane, that is the session lane
 * followed by the weekly lane (plus the most constrained visible Claude
 * model-scoped weekly limit, such as Fable, when present). Neither slot is
 * guaranteed to carry those windows (some providers put a daily, credit,
 * monthly or account quota there), so any other shape keeps the single menu
 * bar metric.
 */
function pillMetrics(provider: ProviderUsageSnapshot, showWeekly: boolean): PillMetric[] {
  const { primary, secondary } = provider;
  if (
    showWeekly &&
    !primary.isInformational &&
    primary.windowMinutes === SESSION_MINUTES &&
    secondary &&
    !secondary.isInformational &&
    secondary.windowMinutes === WEEK_MINUTES
  ) {
    const metrics: PillMetric[] = [
      { id: "primary", window: primary, lane: "primary" },
      { id: "secondary", window: secondary, lane: "secondary" },
    ];
    const scopedWeekly = selectClaudeScopedWeekly(provider);
    if (scopedWeekly) {
      metrics.push({
        id: `extra-${scopedWeekly.id}`,
        window: scopedWeekly.window,
        lane: "extra",
        extraId: scopedWeekly.id,
        rawLabel: scopedWeekly.title,
      });
    }
    return metrics;
  }
  return [
    {
      id: "selected",
      window: provider.selectedMetric,
      lane: selectedMetricLane(provider),
    },
  ];
}

function metricTone(
  metric: PillMetric,
  providerId: string,
  thresholds: QuotaWarningSettings,
): PillTone {
  const rateWindow = metric.window;
  if (rateWindow.isInformational) return "ok";
  // Tone follows this provider's quota warning thresholds for the shown lane;
  // a window outside the lanes keeps the global thresholds.
  const warningWindow = metric.lane ? quotaWarningWindowForLane(metric.lane) : null;
  const warning = warningWindow
    ? resolveQuotaWarning(thresholds, providerId, warningWindow)
    : {
        enabled: true,
        high: thresholds.highUsageThreshold,
        critical: thresholds.criticalUsageThreshold,
      };
  // A window set to Off keeps only the exhausted tone.
  const highRemaining = warning.enabled ? 100 - warning.high : -1;
  const critRemaining = warning.enabled ? 100 - warning.critical : -1;
  const remaining = Math.max(0, Math.min(100, rateWindow.remainingPercent));
  if (rateWindow.isExhausted || remaining <= critRemaining) return "crit";
  if (remaining <= highRemaining) return "warn";
  return "ok";
}

/** Percentage, or the informational text, for one window. */
function metricLabel(
  rateWindow: RateWindowSnapshot,
  showAsUsed: boolean,
  t: ReturnType<typeof useLocale>["t"],
): string {
  if (rateWindow.isInformational) {
    return localizeProviderText(rateWindow.resetDescription?.trim(), t) || "—";
  }
  const percent = showAsUsed ? rateWindow.usedPercent : rateWindow.remainingPercent;
  return `${Math.round(Math.max(0, Math.min(100, percent)))}%`;
}

/** Reset text for a window, or null; informational text is never reset wording. */
function useWindowResetText(
  rateWindow: RateWindowSnapshot | null,
  relative: boolean,
): string | null {
  const informational = rateWindow?.isInformational === true;
  return useFormattedResetTime(
    rateWindow?.resetsAt ?? null,
    rateWindow && !informational ? resetDescriptionFallback(rateWindow) : null,
    relative,
  );
}

/** The percentage and optional inline reset for one metric. */
function MetricSegment({
  label,
  rateWindow,
  resetText,
  inlineReset,
  showResetInline,
  resetIconSize,
  problemLabel,
  textLabel = false,
}: {
  label: string;
  rateWindow: RateWindowSnapshot;
  resetText: string | null;
  inlineReset: string | null;
  showResetInline: boolean;
  resetIconSize: number;
  /** Set while the provider is in an error state; replaces the percentage. */
  problemLabel: string | null;
  /** The label is provider text (a balance), so it sizes like informational text. */
  textLabel?: boolean;
}) {
  // Only percentages size the warning placeholder; text labels would widen the
  // pill after an error.
  const lastPercentageLabel = useRef("0%");
  if (!problemLabel && !rateWindow.isInformational && !textLabel) lastPercentageLabel.current = label;

  return (
    <span className="floatbar__text" data-tauri-drag-region>
      <span className="floatbar__pct" aria-label={problemLabel ?? undefined} data-tauri-drag-region>
        {problemLabel ? (
          <>
            <span aria-hidden="true" style={{ visibility: "hidden" }}>{lastPercentageLabel.current}</span>
            <span className="floatbar__warning" aria-hidden="true">!</span>
          </>
        ) : label}
      </span>
      {!problemLabel && showResetInline && resetText && inlineReset && (
        <span
          className="floatbar__reset"
          title={resetText}
          aria-label={resetText}
          data-tauri-drag-region
        >
          <ResetIcon size={resetIconSize} />
          <span className="floatbar__reset-time" data-tauri-drag-region>
            {inlineReset}
          </span>
        </span>
      )}
    </span>
  );
}

/**
 * The capacity pill shown for a single provider.
 *
 * Color follows usage: green default, amber when remaining drops below the
 * high-usage threshold, red when remaining is below the critical threshold
 * or the provider is exhausted. With two metrics shown, the worse one wins.
 *
 * An informational metric (no budget set, a balance line, no active session)
 * has no quota percentage. Like the tray card and the tray tooltip, the pill
 * shows its text instead, keeps the neutral tone, and never turns that text
 * into reset wording.
 */
function ProviderPill({
  provider,
  thresholds,
  showAsUsed,
  scale,
  showResetInline,
  showWeekly,
  resetRelative,
  usedSuffix,
  remainingSuffix,
  stateLabel,
}: {
  provider: ProviderUsageSnapshot;
  thresholds: QuotaWarningSettings;
  showAsUsed: boolean;
  scale: number;
  showResetInline: boolean;
  showWeekly: boolean;
  resetRelative: boolean;
  usedSuffix: string;
  remainingSuffix: string;
  stateLabel: string;
}) {
  const { t, language } = useLocale();
  const state = describeProviderState(provider.errorState);
  // An error collapses the pill to its first metric with a warning mark.
  const metrics = pillMetrics(provider, showWeekly && !state.isProblem);
  // A balance-only provider (upstream `balanceOnly`) reports no quota
  // percentage, so its single metric shows the balance text instead.
  const balanceText = localizeProviderText(provider.balanceText?.trim(), t) || null;
  // Only the primary (balance) lane: a selected extra window keeps its own label.
  const showBalance = metrics.length === 1 && metrics[0].lane === "primary" ? balanceText : null;
  const resetTexts = [
    useWindowResetText(showBalance ? null : metrics[0].window, resetRelative),
    useWindowResetText(metrics[1]?.window ?? null, resetRelative),
    useWindowResetText(metrics[2]?.window ?? null, resetRelative),
  ];
  const inlineResets = metrics.map((metric, index) =>
    resetTexts[index]
      ? inlineResetTime(resetTexts[index], metric.window.resetsAt, resetRelative)
      : null,
  );
  // Keep Session and Weekly reset indicators intact; suppress only an appended
  // scoped-weekly reset when it shares the exact same reset instant as Weekly.
  const showSegmentReset = metrics.map(
    (metric, index) =>
      showResetInline &&
      Boolean(inlineResets[index]) &&
      !(
        index === 2 &&
        metrics[1] &&
        sameResetInstant(metrics[1].window, metric.window)
      ),
  );

  let tone: PillTone = "ok";
  if (state.isProblem) tone = "crit";
  else {
    metrics.forEach((metric, index) => {
      const next =
        index === 0 && showBalance
          ? metric.window.isExhausted
            ? "crit"
            : "ok"
          : metricTone(metric, provider.providerId, thresholds);
      if (TONE_RANK[next] > TONE_RANK[tone]) tone = next;
    });
  }

  const displaySuffix = showAsUsed ? usedSuffix : remainingSuffix;
  // The balance text stands in for the first metric's percentage, so it reads
  // like informational text: no used/left suffix.
  const textOnly = metrics.map(
    (metric, index) => (index === 0 && showBalance !== null) || metric.window.isInformational === true,
  );
  const labels = metrics.map((metric, index) =>
    index === 0 && showBalance ? showBalance : metricLabel(metric.window, showAsUsed, t),
  );
  const metricTitles = metrics.map((metric) => {
    if (!metric.rawLabel) return null;
    const localized = localizeWindowLabel(
      metric.rawLabel,
      t,
      language,
      metric.window.windowMinutes,
      metric.extraId,
    );
    return localized.trim() || metric.rawLabel.trim() || null;
  });
  const title = state.isProblem
    ? `${provider.displayName}: ${stateLabel}`
    : metrics
        .map((metric, index) => {
          const resetText = resetTexts[index];
          const detailText = localizeProviderText(windowDetailText(metric.window), t) || null;
          const prefix = metricTitles[index]
            ? `${provider.displayName} (${metricTitles[index]})`
            : provider.displayName;
          const head = textOnly[index]
            ? `${prefix}: ${labels[index]}`
            : `${prefix}: ${labels[index]} ${displaySuffix}`;
          return [head, resetText, detailText].filter(Boolean).join("\n");
        })
        .join("\n");

  // Screen readers get the provider, the same value text and the reset text
  // the pill shows. A problem keeps its state label in the name.
  const accessibleName = state.isProblem
    ? `${provider.displayName}, ${stateLabel}`
    : [
        provider.displayName,
        ...metrics.flatMap((metric, index) => [
          metricTitles[index],
          textOnly[index] ? labels[index] : `${labels[index]} ${displaySuffix}`,
          resetTexts[index],
        ]),
      ]
        .filter(Boolean)
        .join(", ");

  const brand = getProviderIcon(provider.providerId).brandColor;
  const iconSize = Math.round(11 * scale);
  const resetIconSize = Math.round(10 * scale);

  return (
    <div
      className={`floatbar__pill floatbar__pill--${tone}`}
      role="group"
      aria-label={accessibleName}
      title={title}
      data-tauri-drag-region
      style={brandStyle(brand)}
    >
      <span className="floatbar__provider-icon" data-tauri-drag-region>
        <ProviderIcon providerId={provider.providerId} size={iconSize} />
      </span>
      {metrics.map((metric, index) => (
        <span key={metric.lane ?? metric.id} className="floatbar__segment" data-tauri-drag-region>
          {index > 0 && <span className="floatbar__divider" aria-hidden="true" data-tauri-drag-region />}
          <MetricSegment
            label={labels[index]}
            rateWindow={metric.window}
            resetText={resetTexts[index]}
            inlineReset={inlineResets[index]}
            showResetInline={showSegmentReset[index]}
            resetIconSize={resetIconSize}
            problemLabel={state.isProblem ? stateLabel : null}
            textLabel={index === 0 && showBalance !== null}
          />
        </span>
      ))}
    </div>
  );
}

/**
 * The always-on-top floating capacity bar.
 *
 * Renders a tiny strip of provider pills. Listens to the same provider
 * refresh cycle as the rest of the app via `useProviders`, and reacts to
 * setting changes (filter list, orientation) live without a reload.
 */
export default function FloatBar({ state }: { state: BootstrapState }) {
  const { t } = useLocale();
  const { providers } = useProviders({
    refreshOnMount: false,
  });
  const startDrag = useCallback((event: MouseEvent<HTMLElement>) => {
    if (event.button !== 0) return;
    void getCurrentWindow().startDragging().catch(() => {});
  }, []);

  // Mark the body so our CSS can strip the dark theme background — the
  // floatbar window is meant to be fully transparent around the pills.
  useEffect(() => {
    document.body.classList.add("floatbar-window");
    return () => {
      document.body.classList.remove("floatbar-window");
    };
  }, []);

  // Local settings: event stream is source of truth after mount; re-seed
  // if the bootstrap prop identity changes (rare parent remount path).
  const [settings, setSettings] = useState(state.settings);
  const [settingsSeed, setSettingsSeed] = useState(state.settings);
  if (state.settings !== settingsSeed) {
    setSettingsSeed(state.settings);
    setSettings(state.settings);
  }
  const [localCosts, setLocalCosts] = useState<Record<string, FloatBarCostSummary>>({});

  // The detached floatbar should keep usage fresh, but it must not open or
  // focus any other surface. Refresh data only; provider-updated events feed
  // this window when the backend completes. Respect Low Power Mode's 30-min
  // floor for automatic ticks (manual refresh stays elsewhere/immediate).
  useEffect(() => {
    const baseMs = Math.max(60_000, settings.refreshIntervalSecs * 1000);
    const intervalMs = settings.lowPowerMode
      ? Math.max(baseMs, 30 * 60 * 1000)
      : baseMs;
    const tick = () => {
      void refreshProvidersIfStale().catch(() => {});
    };
    tick();
    const id = setInterval(tick, intervalMs);
    return () => clearInterval(id);
  }, [settings.refreshIntervalSecs, settings.lowPowerMode]);

  useTauriEvent(EVENTS.FLOAT_BAR_CONFIG_CHANGED, () => {
    void getSettingsSnapshot().then(setSettings).catch(() => {});
  }, []);
  // A provider reorder only emits settings-changed; re-read so the
  // provider-order mode follows it live.
  useTauriEvent(EVENTS.SETTINGS_CHANGED, () => {
    void getSettingsSnapshot().then(setSettings).catch(() => {});
  }, []);

  // Orientation flips re-lay-out the bar without recreating the window.
  const orientation: "horizontal" | "vertical" =
    settings.floatBarOrientation === "vertical" ? "vertical" : "horizontal";
  const style = settings.floatBarStyle === "taskbar" ? "taskbar" : "floating";
  const filterIds = settings.floatBarProviderIds;
  const scale = Math.max(0.75, Math.min(2, settings.floatBarScale / 100));
  const showResetInline = settings.floatBarShowResetInline;
  const showWeekly = settings.floatBarShowWeekly;
  const showCost = settings.floatBarShowCost;
  const useProviderOrder = settings.floatBarUseProviderOrder;
  const visible = useMemo(() => {
    const enabled = new Set(settings.enabledProviders);
    let list = providers.filter((p) => enabled.has(p.providerId));
    if (filterIds && filterIds.length > 0) {
      const wanted = new Set(filterIds);
      list = list.filter((p) => wanted.has(p.providerId));
    }
    if (useProviderOrder) {
      return orderProviderSnapshots(
        list,
        state.providers,
        settings.enabledProviders,
        settings.providerOrder,
      );
    }
    return [...list].sort(
      (a, b) =>
        b.selectedMetric.usedPercent - a.selectedMetric.usedPercent,
    );
  }, [
    providers,
    settings.enabledProviders,
    settings.providerOrder,
    filterIds,
    useProviderOrder,
    state.providers,
  ]);

  const visibleCostTargets = useMemo<FloatBarCostTarget[]>(
    () =>
      showCost
        ? visible.map((provider) => ({
            key: providerCostKey(provider),
            providerId: provider.providerId,
            displayName: provider.displayName,
          }))
        : [],
    [showCost, visible],
  );

  useEffect(() => {
    let cancelled = false;
    const targets = visibleCostTargets;

    if (targets.length === 0) {
      setLocalCosts({});
      return () => {
        cancelled = true;
      };
    }

    Promise.allSettled(
      targets.map(async (target) => {
        const localUsage = await getProviderLocalUsageSummary(target.providerId);
        if (!hasLocalCost(localUsage)) return null;
        return {
          key: target.key,
          providerId: target.providerId,
          displayName: target.displayName,
          todayCost: localUsage.todayCost,
          periodCost: localUsage.periodCost,
          period: localUsage.reportingPeriod,
          todayCostIsLowerBound: localUsage.tokensAreLowerBound === true || (localUsage.todayUnpricedRequestCount ?? 0) > 0,
          periodCostIsLowerBound: localUsage.tokensAreLowerBound === true || (localUsage.periodUnpricedRequestCount ?? 0) > 0,
        } satisfies FloatBarCostSummary;
      }),
    )
      .then((results) => {
        if (cancelled) return;
        const next: Record<string, FloatBarCostSummary> = {};
        for (const result of results) {
          if (result.status === "fulfilled" && result.value) {
            next[result.value.key] = result.value;
          }
        }
        setLocalCosts(next);
      })
      .catch(() => {
        if (!cancelled) setLocalCosts({});
      });

    return () => {
      cancelled = true;
    };
    // A History window or "Track costs" change re-reads the local usage summaries.
  }, [visibleCostTargets, settings.costReportingPeriod, settings.costUsageEnabled]);

  const visibleCosts = visible
    .map((provider) => localCosts[providerCostKey(provider)])
    .filter((summary): summary is FloatBarCostSummary => Boolean(summary));
  const visibleCostValuesKey = visibleCosts
    .map((summary) => `${summary.key}:${summary.todayCost ?? ""}:${summary.period ?? ""}:${summary.periodCost ?? ""}:${summary.todayCostIsLowerBound ? "lower" : ""}:${summary.periodCostIsLowerBound ? "lower" : ""}`)
    .join("|");
  // Keep the native floatbar window fitted when late data/fonts/icons change layout.
  const lastResizeRef = useRef<{ w: number; h: number } | null>(null);
  const resizeRafRef = useRef<number | null>(null);
  const resizeToContent = useCallback(() => {
    const el = document.querySelector<HTMLElement>(".floatbar");
    if (!el) return;
    if (resizeRafRef.current !== null) {
      cancelAnimationFrame(resizeRafRef.current);
    }
    resizeRafRef.current = requestAnimationFrame(() => {
      resizeRafRef.current = null;
      const rect = el.getBoundingClientRect();
      const padding = 8;
      const dpr =
        Number.isFinite(window.devicePixelRatio) && window.devicePixelRatio > 0
          ? window.devicePixelRatio
          : 1;
      // DOM measurements are CSS pixels; the native command accepts physical
      // pixels so the window remains correctly sized on scaled displays.
      const w = Math.ceil(Math.ceil(rect.width + padding) * dpr);
      const h = Math.ceil(Math.ceil(rect.height + padding) * dpr);
      const last = lastResizeRef.current;
      if (last && Math.abs(last.w - w) <= 1 && Math.abs(last.h - h) <= 1) return;
      lastResizeRef.current = { w, h };
      void resizeFloatBar(w, h).catch(() => {});
    });
  }, []);

  useEffect(() => {
    resizeToContent();
  }, [
    resizeToContent,
    visible.length,
    visibleCostValuesKey,
    orientation,
    style,
    scale,
    showResetInline,
    showWeekly,
    settings.resetTimeRelative,
  ]);

  useEffect(() => {
    const el = document.querySelector<HTMLElement>(".floatbar");
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(resizeToContent);
    observer.observe(el);
    return () => observer.disconnect();
  }, [resizeToContent]);

  useEffect(() => {
    // Re-measure after moving onto a monitor with a different scale factor.
    window.addEventListener("resize", resizeToContent);
    return () => window.removeEventListener("resize", resizeToContent);
  }, [resizeToContent]);

  useEffect(
    () => () => {
      if (resizeRafRef.current !== null) {
        cancelAnimationFrame(resizeRafRef.current);
      }
    },
    [],
  );

  const opacityFraction = Math.max(0.3, Math.min(1, settings.floatBarOpacity / 100));

  return (
    <div
      role="button"
      tabIndex={-1}
      aria-label={t("AppName")}
      className={`floatbar floatbar--${orientation} floatbar--${style}${settings.floatBarDarkText ? " floatbar--light-bg" : ""}`}
      data-tauri-drag-region
      onMouseDown={startDrag}
      style={
        {
          opacity: opacityFraction,
          "--floatbar-scale": scale,
        } as CSSProperties
      }
    >
      <div className="floatbar__handle" data-tauri-drag-region aria-hidden />
      {visible.length === 0 ? (
        <div className="floatbar__empty" data-tauri-drag-region>
          {t("FloatBarNoProviders")}
        </div>
      ) : (
        <>
          {visible.map((p) => (
            <ProviderPill
              key={providerCostKey(p)}
              provider={p}
              thresholds={settings}
              showAsUsed={settings.showAsUsed}
              scale={scale}
              showResetInline={showResetInline}
              showWeekly={showWeekly}
              resetRelative={settings.resetTimeRelative}
              usedSuffix={t("PanelUsedSuffix")}
              remainingSuffix={t("PanelLeftSuffix")}
              stateLabel={t(describeProviderState(p.errorState).labelKey)}
            />
          ))}
          {visibleCosts.map((summary) => (
            <CostPill
              key={`cost:${summary.key}`}
              summary={summary}
              scale={scale}
              todayLabel={t("PanelToday")}
              periodLabel={costPeriodShortLabel(summary.period, t)}
              estimateLabel={t("OverviewSpendEstimate")}
            />
          ))}
        </>
      )}
    </div>
  );
}
