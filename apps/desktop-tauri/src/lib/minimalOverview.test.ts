import { describe, expect, it } from "vitest";
import { makeRateWindow, makeUsageSnapshot } from "../test/fixtures";
import { fromFtl } from "../test/localeHarness";
import type { ProviderUsageSnapshot } from "../types/bridge";
import {
  type MinimalOverviewOptions,
  minimalOverviewRows,
  minimalOverviewWindow,
  resetProximity,
} from "./minimalOverview";
import { WEEK_MINUTES } from "./metricRowModel";
import type { OverviewEntry } from "./overviewAccountRows";

const NOW = Date.parse("2026-12-21T16:00:00Z");
const HOUR = 3_600_000;
const en = fromFtl("en-US.ftl");

function makeCost(): NonNullable<ProviderUsageSnapshot["cost"]> {
  return {
    used: 0,
    limit: null,
    remaining: null,
    currencyCode: "USD",
    period: "Monthly",
    resetsAt: null,
    formattedUsed: "$0.00",
    formattedLimit: null,
    balance: null,
    balanceUpdatedAt: null,
    accountId: null,
    formattedBalance: null,
    daily: [],
    alwaysVisible: false,
  };
}

function weekly(usedPercent: number, resetsInHours: number | null) {
  return makeRateWindow(usedPercent, {
    windowMinutes: WEEK_MINUTES,
    resetsAt: resetsInHours === null ? null : new Date(NOW + resetsInHours * HOUR).toISOString(),
  });
}

function entry(
  id: string,
  overrides: Partial<ProviderUsageSnapshot> = {},
  accountId: string | null = null,
): OverviewEntry {
  const provider = makeUsageSnapshot(id, overrides);
  return {
    key: accountId === null ? id : `${id}/${accountId}`,
    provider,
    accountId,
    accountSession: accountId === null ? null : provider.primary,
  };
}

function rows(entries: OverviewEntry[], options: Partial<MinimalOverviewOptions> = {}) {
  return minimalOverviewRows(
    entries,
    {
      showAsUsed: false,
      resetTimeRelative: true,
      resetTimeShowBoth: false,
      hidePersonalInfo: false,
      providerMetrics: {},
      now: NOW,
      ...options,
    },
    en,
  );
}

describe("resetProximity", () => {
  it.each([
    [1, "within24h"],
    [24 * HOUR, "within24h"],
    [24 * HOUR + 1, "within48h"],
    [48 * HOUR, "within48h"],
    [48 * HOUR + 1, "later"],
    [0, "unknown"],
    [-1, "unknown"],
    [Number.NaN, "unknown"],
  ])("puts a reset %d ms away in %s", (offset, expected) => {
    expect(resetProximity(NOW + offset, NOW)).toBe(expected);
  });
});

describe("minimalOverviewWindow", () => {
  const session = makeRateWindow(90, { windowMinutes: 300 });
  const week = weekly(10, 50);
  const lanes = { primary: session, secondary: week, selectedMetric: session };

  it("shows the weekly quota on Automatic", () => {
    expect(minimalOverviewWindow(entry("codex", lanes), "automatic")).toBe(week);
  });

  it("falls back to the backend's Automatic pick without a weekly quota", () => {
    const monthly = makeRateWindow(40, { windowMinutes: 43_200 });
    const cursor = entry("cursor", { secondary: monthly, selectedMetric: monthly });
    expect(minimalOverviewWindow(cursor, "automatic")).toBe(monthly);
  });

  it("follows a metric the user chose", () => {
    expect(minimalOverviewWindow(entry("codex", lanes), "session")).toBe(session);
    const extra = makeRateWindow(5);
    expect(
      minimalOverviewWindow(entry("codex", { ...lanes, selectedMetric: extra }), "extra:spark"),
    ).toBe(extra);
  });

  it("resolves a chosen metric from an account row's own data", () => {
    const row = entry("codex", lanes, "work");
    expect(minimalOverviewWindow(row, "automatic")).toBe(week);
    expect(minimalOverviewWindow(row, "weekly")).toBe(week);
    expect(minimalOverviewWindow(row, "session")).toBe(session);
    expect(minimalOverviewWindow(row, "tokensPerMinute")).toBe(week);
  });

  it("shows no session for an account that reported none", () => {
    const row = { ...entry("codex", lanes, "work"), accountSession: null };
    expect(minimalOverviewWindow(row, "session")).toBeNull();
    expect(minimalOverviewWindow(row, "automatic")).toBe(week);
  });

  it.each([
    "model",
    "tertiary",
    "credits",
    "extraUsage",
    "monthlyPlan",
    "average",
    "extra:spark",
  ] as const)(
    "never swaps in another quota when an account has no %s reading",
    (metric) => {
      expect(minimalOverviewWindow(entry("codex", lanes, "work"), metric)).toBeNull();
    },
  );

  it("reads an account's credits from its own spend limit", () => {
    const cost = { ...makeCost(), used: 5, limit: 20, resetsAt: week.resetsAt };
    expect(minimalOverviewWindow(entry("codex", { ...lanes, cost }, "work"), "credits")).toMatchObject(
      { usedPercent: 25, resetsAt: week.resetsAt },
    );
  });
});

describe("minimalOverviewRows", () => {
  it("sorts by the next reset and keeps the order of unknown ones at the end", () => {
    const result = rows([
      entry("none-a"),
      entry("later", { secondary: weekly(0, 90) }),
      entry("passed", { secondary: weekly(55, -1) }),
      entry("next", { secondary: weekly(15, 48) }),
      entry("soon", { secondary: weekly(20, 24) }),
    ]);
    expect(result.map((row) => [row.key, row.value, row.reset, row.proximity])).toEqual([
      ["soon", "80%", "1d", "within24h"],
      ["next", "85%", "2d", "within48h"],
      ["later", "100%", "3d 18h", "later"],
      ["none-a", "100%", "—", "unknown"],
      ["passed", "—", "—", "unknown"],
    ]);
  });

  it("follows show-as-used and describes the whole row", () => {
    const [row] = rows([entry("codex", { displayName: "Codex", secondary: weekly(20, 24) })], {
      showAsUsed: true,
    });
    expect(row.value).toBe("20%");
    expect(row.description).toBe("Codex, 20% used, Resets in 1d");
  });

  it("shows the countdown and the clock time together when both are chosen", () => {
    const [row] = rows([entry("codex", { displayName: "Codex", secondary: weekly(20, 24) })], {
      resetTimeRelative: false,
      resetTimeShowBoth: true,
    });
    expect(row.reset).toMatch(/^1d \([A-Z][a-z]{2},? \d{1,2}:\d{2}\s[AP]M\)$/);
    expect(row.description).toMatch(/^Codex, 80% left, Resets in 1d \(.+\)$/);
  });

  it("marks estimates and shows a balance in place of a percent", () => {
    const result = rows([
      entry("estimated", { quotaEstimated: true, secondary: weekly(20, 24) }),
      entry("balance", { balanceText: "$4.20" }),
    ]);
    expect(result.map((row) => row.value)).toEqual(["~80%", "$4.20"]);
  });

  it("shows no reading for a failed provider and hides emails in its error", () => {
    const failed = entry("codex", {
      displayName: "Codex",
      secondary: weekly(20, 24),
      error: "Sign in again as user@example.com",
    });
    expect(rows([failed])[0]).toMatchObject({
      value: "—",
      proximity: "unknown",
      description: "Codex, Sign in again as user@example.com",
    });
    expect(rows([failed], { hidePersonalInfo: true })[0].description).not.toContain("@");
  });

  it("keeps the last reading after a failed refresh", () => {
    const retained = entry("codex", { secondary: weekly(20, 24), quotaRefreshFailed: true });
    expect(rows([retained])[0]).toMatchObject({ value: "80%", proximity: "within24h" });
  });

  it("shows an error that comes with a retained reading", () => {
    const surfaced = entry("claude", {
      displayName: "Claude",
      secondary: weekly(20, 24),
      quotaRefreshFailed: true,
      error: "Blocked by Cloudflare",
    });
    expect(rows([surfaced])[0]).toMatchObject({
      value: "—",
      proximity: "unknown",
      description: "Claude, Blocked by Cloudflare",
    });
  });

  it("shows no reading for an account without the chosen metric", () => {
    const row = entry("claude", { secondary: weekly(20, 24) }, "work");
    expect(rows([row], { providerMetrics: { claude: "model" } })[0]).toMatchObject({
      value: "—",
      reset: "—",
      proximity: "unknown",
    });
  });

  it("names the account on an account row", () => {
    const row = entry("codex", { displayName: "Codex", accountEmail: "Account 1" }, "work");
    expect(rows([row])[0]).toMatchObject({ key: "codex/work", name: "Codex · Account 1" });
  });
});
