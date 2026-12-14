import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const tauriMocks = vi.hoisted(() => ({
  getDeepSeekPricingStatus: vi.fn(),
}));
vi.mock("../../../../lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../../lib/tauri")>()),
  ...tauriMocks,
}));

const STRINGS: Record<string, string> = {
  PanelUsageDetails: "Usage details",
  PanelOnPaceBudget: "On-pace budget",
  PanelNow: "now",
  PanelOneHour: "1h",
  PanelFiveHours: "5h",
  PanelTodayBudget: "today",
  PanelExpected: "Expected",
  PanelActual: "Actual",
  DeepSeekPricingTitle: "DeepSeek pricing",
  DeepSeekPricingOffPeak: "Off-peak hours",
  DeepSeekPricingCurrent: "Current local time:",
  DeepSeekPricingNext: "Next transition:",
  DeepSeekPricingEffective: "Effective local time:",
  DeepSeekPricingAdvice: "Official schedule",
  SessionEquivalentEstimate: "Estimated: {} {}",
  SessionQuotaLeftSingular: "session quota left",
  SessionQuotaLeftPlural: "session quotas left",
};
vi.mock("../../../../hooks/useLocale", () => ({
  useLocale: () => ({ t: (key: string) => STRINGS[key] ?? key, language: "english" }),
}));

import type {
  ProviderUsageSnapshot,
  RateWindowSnapshot,
  WindowPaceDetail,
} from "../../../../types/bridge";
import {
  formatSessionEquivalentEstimate,
  UsageDetailsSection,
} from "./UsageDetailsSection";

const WEEK = 7 * 24 * 60;

function window(usedPercent: number, windowMinutes: number | null, resetsAt: string | null) {
  return {
    usedPercent,
    remainingPercent: 100 - usedPercent,
    windowMinutes,
    resetsAt,
    resetDescription: null,
    isExhausted: false,
    reservePercent: null,
    reserveDescription: null,
    reserveWillLastToReset: false,
    reserveEtaSeconds: null,
  } as RateWindowSnapshot;
}

function snapshot(overrides: Partial<ProviderUsageSnapshot> = {}): ProviderUsageSnapshot {
  const primary = window(20, 5 * 60, null);
  return {
    providerId: "claude",
    displayName: "Claude",
    primary,
    selectedMetric: primary,
    primaryLabel: "Session",
    secondary: null,
    modelSpecific: null,
    tertiary: null,
    extraRateWindows: [],
    cost: null,
    planName: null,
    accountEmail: null,
    sourceLabel: "oauth",
    updatedAt: "2026-10-11T00:00:00Z",
    error: null,
    errorState: "unknown",
    pace: null,
    accountOrganization: null,
    trayStatusLabel: null,
    fetchDurationMs: null,
    ...overrides,
  } as ProviderUsageSnapshot;
}

describe("formatSessionEquivalentEstimate", () => {
  const t = (key: string) => STRINGS[key] ?? key;
  const forecast = (n: number) =>
    ({ estimatedWindowsToExhaustWeekly: n }) as ProviderUsageSnapshot["sessionEquivalentForecast"];
  it("rounds to one decimal and pluralizes", () => {
    expect(formatSessionEquivalentEstimate(forecast(3.04), t)).toBe("Estimated: 3 session quotas left");
    expect(formatSessionEquivalentEstimate(forecast(0.5), t)).toBe("Estimated: 0.5 session quota left");
    expect(formatSessionEquivalentEstimate(null, t)).toBeNull();
  });
  it("takes its wording from the locale strings", () => {
    const tagged = (key: string) => `[${key}]`;
    expect(formatSessionEquivalentEstimate(forecast(3.04), tagged)).toBe("[SessionEquivalentEstimate]");
  });
});

describe("UsageDetailsSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    tauriMocks.getDeepSeekPricingStatus.mockResolvedValue(null);
  });

  it("renders nothing without a live snapshot or any planning detail", () => {
    const { container, rerender } = render(<UsageDetailsSection provider={null} />);
    expect(container).toBeEmptyDOMElement();
    rerender(<UsageDetailsSection provider={snapshot()} />);
    expect(container).toBeEmptyDOMElement();
  });

  it("shows the on-pace budget and projection chart for a weekly window", () => {
    // The budget and chart values come from Rust; the section only draws them.
    const paces: WindowPaceDetail[] = [
      {
        windowId: "secondary",
        budget: { now: 20, nextHour: 21, nextFiveHours: 45, today: 30 },
        chart: { elapsedPercent: 60, usedPercent: 20, projectedPercent: 33.3 },
      },
    ];
    render(
      <UsageDetailsSection
        provider={snapshot({ secondary: window(20, WEEK, null), secondaryLabel: "Weekly" })}
        paces={paces}
      />,
    );
    expect(screen.getByRole("heading", { name: "Usage details" })).toBeInTheDocument();
    expect(screen.getByText(/On-pace budget/)).toBeInTheDocument();
    expect(screen.getByText("now 20%")).toBeInTheDocument();
    expect(screen.getByText("1h 21%")).toBeInTheDocument();
    expect(screen.getByRole("img", { name: /PaceChartAriaLabel/i })).toBeInTheDocument();
  });

  it("shows the on-pace budget without a chart when Rust sends no chart", () => {
    const paces: WindowPaceDetail[] = [
      {
        windowId: "secondary",
        budget: { now: 20, nextHour: 21, nextFiveHours: 45, today: 30 },
        chart: null,
      },
    ];
    render(
      <UsageDetailsSection
        provider={snapshot({ secondary: window(20, WEEK, null), secondaryLabel: "Weekly" })}
        paces={paces}
      />,
    );
    expect(screen.getByText(/On-pace budget/)).toBeInTheDocument();
    expect(screen.getByText("now 20%")).toBeInTheDocument();
    expect(screen.queryByRole("img", { name: /PaceChartAriaLabel/i })).not.toBeInTheDocument();
  });

  it("skips the on-pace budget when the snapshot is not pace-authoritative", () => {
    // A Vercel spend budget: a monthly window with a reset. Rust computed a
    // budget for it, but the snapshot does not allow pace, so it must not show.
    const resetsAt = new Date(Date.now() + 17 * 24 * 60 * 60 * 1000).toISOString();
    const paces: WindowPaceDetail[] = [
      {
        windowId: "primary",
        budget: { now: 50, nextHour: 51, nextFiveHours: 60, today: 55 },
        chart: null,
      },
    ];
    const { container } = render(
      <UsageDetailsSection
        provider={snapshot({
          providerId: "vercel",
          displayName: "Vercel",
          primary: window(50, 31 * 24 * 60, resetsAt),
          primaryLabel: "Personal budget",
          sourceLabel: "api",
          paceAuthoritative: false,
        })}
        paces={paces}
      />,
    );
    expect(container).toBeEmptyDOMElement();
    expect(screen.queryByText(/On-pace budget/)).not.toBeInTheDocument();
  });

  it("skips budgets for windows shorter than a week", () => {
    // Rust returns a budget for the 5-hour window; the weekly filter still drops it.
    const paces: WindowPaceDetail[] = [
      {
        windowId: "primary",
        budget: { now: 10, nextHour: 12, nextFiveHours: 20, today: 15 },
        chart: null,
      },
    ];
    const { container } = render(
      <UsageDetailsSection provider={snapshot({ primary: window(31, 5 * 60, null) })} paces={paces} />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it("shows the forecast and expected versus actual pace bars", () => {
    const { container } = render(
      <UsageDetailsSection
        provider={snapshot({
          sessionEquivalentForecast: {
            estimatedWindowsToExhaustWeekly: 2.5,
          } as ProviderUsageSnapshot["sessionEquivalentForecast"],
          pace: {
            monthlyLimitBlock: null,
            stage: "ahead",
            deltaPercent: 12.5,
            willLastToReset: false,
            etaSeconds: 3600,
            expectedUsedPercent: 40,
            actualUsedPercent: 52.5,
          },
        })}
      />,
    );
    expect(screen.getByText("Estimated: 2.5 session quotas left")).toBeInTheDocument();
    expect(screen.getByText("+12.5%")).toBeInTheDocument();
    const fills = container.querySelectorAll<HTMLElement>(".provider-usage-details__pace-fill");
    expect(fills[0].style.width).toBe("40%");
    expect(fills[1].style.width).toBe("52.5%");
  });

  it("follows the pace sign preference for the pace delta", () => {
    const pacedSnapshot = (deltaPercent: number) =>
      snapshot({
        pace: {
          monthlyLimitBlock: null,
          stage: deltaPercent < 0 ? "behind" : "ahead",
          deltaPercent,
          willLastToReset: deltaPercent < 0,
          etaSeconds: null,
          expectedUsedPercent: 40,
          actualUsedPercent: 40 + deltaPercent,
        },
      });
    const { rerender } = render(<UsageDetailsSection provider={pacedSnapshot(-14)} />);
    expect(screen.getByText("-14.0%")).toBeInTheDocument();
    rerender(<UsageDetailsSection provider={pacedSnapshot(-14)} paceReservePositive />);
    expect(screen.getByText("+14.0%")).toBeInTheDocument();
    rerender(<UsageDetailsSection provider={pacedSnapshot(12.5)} paceReservePositive />);
    expect(screen.getByText("-12.5%")).toBeInTheDocument();
  });

  it("drops pace detail for providers whose pace is not meaningful", () => {
    const { container } = render(
      <UsageDetailsSection
        provider={snapshot({
          providerId: "opencodego",
          sourceLabel: "Local estimate",
          paceAuthoritative: false,
          sessionEquivalentForecast: {
            estimatedWindowsToExhaustWeekly: 2,
          } as ProviderUsageSnapshot["sessionEquivalentForecast"],
        })}
      />,
    );
    expect(container).toBeEmptyDOMElement();
  });

  it("shows DeepSeek pricing", async () => {
    tauriMocks.getDeepSeekPricingStatus.mockResolvedValue({
      period: "offPeak",
      currentLocalTime: "2026-08-17 05:00:00 UTC",
      nextTransitionLocalTime: "2026-08-17 06:00:00 UTC",
      effectiveLocalTime: "2026-08-16 18:00:00 EDT",
    });
    render(<UsageDetailsSection provider={snapshot({ providerId: "deepseek" })} />);
    expect(await screen.findByText("DeepSeek pricing: Off-peak hours")).toBeInTheDocument();
    expect(screen.getByText("Next transition: 2026-08-17 06:00:00 UTC")).toBeInTheDocument();
  });
});
