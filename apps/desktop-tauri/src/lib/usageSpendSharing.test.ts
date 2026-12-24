import { describe, expect, it, vi } from "vitest";

import {
  formatSpendTokens,
  formatUsageSpendReportingDay,
  formatSpendMetric,
  formatUsd,
  filterUsageSpendSummaryForOverview,
  usageSpendShareColumns,
  usageSpendShareFooter,
  usageSpendSubscriptionCaption,
} from "./usageSpendSharing";
import type { SpendContract, UsageSpendRow, UsageSpendSummary } from "../types/bridge";

describe("usage spend sharing", () => {
  it("labels a mixed-pricing subtotal without presenting it as a total", () => {
    expect(formatSpendMetric(null, 1_500, "USD", "tokens", 0.0125)).toMatch(/^≥.* known/);
  });

  it("marks a lower-bound token count with a floor sign and leaves exact counts bare", () => {
    const floor = formatSpendMetric(null, 1_500, "USD", "tokens", 0.0125, undefined, true);
    expect(floor).toContain(`≥${(1_500).toLocaleString()} tokens`);
    expect(floor).toMatch(/^≥.* known/);
    const exact = formatSpendMetric(null, 1_500, "USD", "tokens", null, undefined, false);
    expect(exact).toBe(`${(1_500).toLocaleString()} tokens`);
  });

  it("marks both cost and tokens from an incomplete scan with a floor sign", () => {
    const floor = formatSpendMetric(1.5, 900, "USD", "tokens", null, undefined, true);
    const [costPart, tokenPart] = floor.split(" · ");
    expect(costPart).toBe(`≥${formatUsd(1.5, "USD")}`);
    expect(tokenPart).toBe("≥900 tokens");
    const exact = formatSpendMetric(1.5, 900, "USD", "tokens", null, undefined, false);
    expect(exact).not.toContain("≥");
  });

  it("keeps the localized subtotal label next to a lower-bound token count", () => {
    const metric = formatSpendMetric(null, 500, "USD", "Token", 6, "{} (teilweise)", true);
    expect(metric).toBe(`${formatUsd(6, "USD")} (teilweise) · ≥500 Token`);
  });

  it("uses the caller's localized subtotal label", () => {
    const metric = formatSpendMetric(null, 500, "USD", "Token", 6, "{} (teilweise)");
    expect(metric).toBe(`${formatUsd(6, "USD")} (teilweise) · 500 Token`);
    expect(metric).not.toContain("known");
  });

  it("renders a complete known-zero total instead of a subtotal", () => {
    const metric = formatSpendMetric(0, 0, "USD", "tokens", 9);
    expect(metric).not.toBe("—");
    expect(metric).not.toContain("≥");
    expect(metric).not.toContain("9.00");
    expect(metric).toContain("0 tokens");
  });

  it.each([
    [0, "0 subscriptions"],
    [1, "1 subscription"],
    [2, "2 subscriptions"],
    [12, "12 subscriptions"],
  ])("uses the correct subscription caption for %i", (count, expected) => {
    expect(usageSpendSubscriptionCaption(count)).toBe(expected);
  });

  it("preserves the reporting day across dashboard timezones", () => {
    expect(formatUsageSpendReportingDay("2026-09-19", "Pacific/Kiritimati")).toBe("Sep 19, 2026");
    expect(formatUsageSpendReportingDay("2026-09-19", "America/Los_Angeles")).toBe("Sep 19, 2026");
    expect(formatUsageSpendReportingDay("2026-10-01", "Pacific/Norfolk")).toBe("Oct 1, 2026");
  });

  it("keeps a zero token count distinct from an unknown one", () => {
    expect(formatSpendTokens(0, "tokens", "Unknown")).toBe("0 tokens");
    expect(formatSpendTokens(8100, "tokens", "Unknown")).toBe("8,100 tokens");
    expect(formatSpendTokens(null, "tokens", "Unknown")).toBe("Unknown");
    expect(formatSpendTokens(undefined, "tokens", "Unknown")).toBe("Unknown");
    expect(formatSpendTokens(-1, "tokens", "Unknown")).toBe("Unknown");
    expect(formatSpendTokens(Number.NaN, "tokens", "Unknown")).toBe("Unknown");
  });

  it("falls back for an invalid dashboard timezone or date", () => {
    expect(formatUsageSpendReportingDay("2026-10-01", "Not/AZone")).toBe("2026-10-01");
    expect(formatUsageSpendReportingDay("2026-02-31", "UTC")).toBe("2026-02-31");
  });

  it("builds the report footer from the included day and row count", () => {
    expect(
      usageSpendShareFooter({
        contract: {} as SpendContract,
        reportingPeriod: "rolling:30",
        rows: [{
          providerId: "codex",
          displayName: "Codex",
          sevenDay: null,
          thirtyDay: null,
          periodCost: null,
          periodTokens: null,
          currency: "USD",
          source: "local",
          includedInOverview: true,
          sevenDayTokens: null,
          thirtyDayTokens: null,
          daily: [],
        }],
        reportingDay: "2026-09-19",
        dashboardTimezone: "UTC",
        costTrackingEnabled: true,
        tokenActivity: [],
        modelGroups: [],
      }),
    ).toBe("Data through Sep 19, 2026 · 1 subscription");
  });

  it("keeps hidden sources out of the Overview share summary", () => {
    const summary: UsageSpendSummary = {
      contract: {} as SpendContract,
      reportingPeriod: "rolling:30",
      reportingDay: "2026-09-19",
      dashboardTimezone: "UTC",
      costTrackingEnabled: true,
      tokenActivity: [],
      modelGroups: [],
      rows: [
        {
          providerId: "codex",
          displayName: "Codex",
          sevenDay: 1,
          thirtyDay: 2,
          periodCost: 1,
          periodTokens: null,
          currency: "USD",
          source: "local",
          includedInOverview: true,
          sevenDayTokens: null,
          thirtyDayTokens: null,
          daily: [],
        },
        {
          providerId: "claude",
          displayName: "Claude",
          sevenDay: 3,
          thirtyDay: 4,
          periodCost: 3,
          periodTokens: null,
          currency: "USD",
          source: "hidden",
          includedInOverview: false,
          sevenDayTokens: null,
          thirtyDayTokens: null,
          daily: [],
        },
      ],
    };

    expect(filterUsageSpendSummaryForOverview(summary).rows.map((row) => row.providerId)).toEqual([
      "codex",
    ]);
  });

  it("adds a labelled History window column while keeping the fixed 7 and 30 day columns", () => {
    const row: UsageSpendRow = {
      providerId: "codex",
      displayName: "Codex",
      sevenDay: 1,
      thirtyDay: 2,
      periodCost: 9,
      periodTokens: 900,
      currency: "USD",
      source: "local",
      includedInOverview: true,
      sevenDayTokens: null,
      thirtyDayTokens: null,
      daily: [],
    };
    const withPeriod = usageSpendShareColumns("Month to date");
    expect(withPeriod.headers).toEqual([
      "Provider",
      "Month to date",
      "7 days",
      "30 days",
      "Currency",
      "Source",
    ]);
    const cells = withPeriod.cellsFor(row);
    expect(cells).toHaveLength(withPeriod.headers.length);
    expect(cells).toHaveLength(withPeriod.colW.length);
    expect(cells[1]).toContain("900");
    expect(cells[2]).not.toContain("900");
  });

  it("shows a partial local history's known subtotal with ≥ in the share card", () => {
    const row: UsageSpendRow = {
      providerId: "grok",
      displayName: "Grok",
      sevenDay: null,
      thirtyDay: null,
      sevenDayTokens: null,
      thirtyDayTokens: null,
      sevenDayEstimate: {
        knownSubtotalUsd: 1,
        coverage: { priced: 0, unpriced: 1, unmetered: 0, estimated: 1 },
      },
      periodCost: null,
      periodTokens: 900,
      periodCostIsPartial: true,
      periodEstimate: {
        knownSubtotalUsd: 5,
        coverage: { priced: 0, unpriced: 1, unmetered: 0, estimated: 1 },
      },
      currency: "USD",
      source: "local Grok sessions · known API list-price subtotal",
      includedInOverview: true,
      daily: [],
    };
    const cells = usageSpendShareColumns("Month to date").cellsFor(row);
    expect(cells[1]).toBe(`≥${formatUsd(5, "USD")} · 900 tokens`);
    expect(cells[2]).toMatch(/^≥.* known$/);
  });

  it("shows a lower-bound token count with a leading ≥ in its share cell", () => {
    const flagged: UsageSpendRow = {
      providerId: "codex",
      displayName: "Codex",
      sevenDay: null,
      thirtyDay: null,
      periodCost: null,
      periodTokens: 900,
      periodTokensLowerBound: true,
      currency: "USD",
      source: "local",
      includedInOverview: true,
      sevenDayTokens: null,
      thirtyDayTokens: null,
      daily: [],
    };
    const cells = usageSpendShareColumns("Month to date").cellsFor(flagged);
    expect(cells[1]).toBe("≥900 tokens");
    expect(cells[2]).toBe("—");
  });


});
