/**
 * Regression property for the 0.85.0 fix in b6e5d9eb8 ("Show the Extra usage
 * reset like the quota rows"): the tray card's Extra usage reset line kept its
 * own rounding and date format, so it could read "Resets: Resets in 2h 59m"
 * instead of the quota rows' wording. For every generated `now`, offset and
 * `resetTimeRelative`, the Extra usage caption must equal the `.menu-metric__reset`
 * text a quota row shows for the same `resetsAt`, and no caption may carry the
 * old "Resets: " prefix.
 */
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as fc from "fast-check";
import { makeRateWindow } from "../../test/fixtures";
import type { CostSnapshotBridge } from "../../types/bridge";
import CardMetricRow from "./CardMetricRow";
import ExtraUsageBlock from "./ExtraUsageBlock";

vi.mock("../../hooks/useLocale", async () => {
  const { fromFtl } = await import("../../test/localeHarness");
  const en = fromFtl("en-US.ftl");
  return { useLocale: () => ({ t: en, language: "english" }) };
});

const currency = vi.hoisted(() => ({
  preferredCode: "AUTO",
  rates: {} as Record<string, number>,
}));

vi.mock("../../hooks/CurrencyProvider", async () => {
  const { formatDisplayCurrency } = await import("../../lib/currency");
  return {
    useCurrency: () => {
      const { preferredCode, rates } = currency;
      return {
        preferredCode,
        rates,
        format: (amount: number | null | undefined, sourceCode: string, sourceSymbol?: string | null) =>
          formatDisplayCurrency(amount, sourceCode, preferredCode, rates, sourceSymbol),
      };
    },
  };
});

function cost(overrides: Partial<CostSnapshotBridge> = {}): CostSnapshotBridge {
  return {
    used: 12.5,
    limit: 50,
    remaining: 37.5,
    currencyCode: "USD",
    period: "this month",
    resetsAt: null,
    formattedUsed: "$12.50",
    formattedLimit: "$50.00",
    balance: null,
    balanceUpdatedAt: null,
    accountId: null,
    formattedBalance: null,
    daily: [],
    alwaysVisible: false,
    ...overrides,
  };
}

const BASE_NOW = new Date(2026, 0, 1, 0, 0).getTime();

function textOf(element: Element | null): string | undefined {
  return element?.textContent?.replace(/\s+/g, " ").trim();
}

afterEach(() => {
  vi.useRealTimers();
});

describe("ExtraUsageBlock reset line (property)", () => {
  it("matches the quota row reset text for every now, offset and format mode", () => {
    fc.assert(
      fc.property(
        fc.record({
          nowMinutes: fc.integer({ min: 0, max: 365 * 24 * 60 }),
          offsetSeconds: fc.integer({ min: -2 * 3_600, max: 9 * 24 * 3_600 }),
          resetTimeRelative: fc.boolean(),
        }),
        ({ nowMinutes, offsetSeconds, resetTimeRelative }) => {
          const now = BASE_NOW + nowMinutes * 60_000;
          const resetsAt = new Date(now + offsetSeconds * 1000).toISOString();
          try {
            vi.useFakeTimers();
            vi.setSystemTime(now);

            const quota = render(
              <CardMetricRow
                title="Session"
                snap={makeRateWindow(37, { resetsAt })}
                lane="primary"
                providerId="claude"
                display={{ resetTimeRelative }}
              />,
            );
            const quotaText = textOf(quota.container.querySelector(".menu-metric__reset"));
            quota.unmount();

            const block = render(
              <ExtraUsageBlock
                providerId="claude"
                cost={cost({ resetsAt })}
                style="detailed"
                resetTimeRelative={resetTimeRelative}
              />,
            );
            const captions = Array.from(
              block.container.querySelectorAll(".card-extra__caption"),
            ).map((element) => textOf(element) ?? "");

            expect(quotaText).toBeTruthy();
            expect(captions[captions.length - 1]).toBe(quotaText);
            expect(captions.some((caption) => caption.startsWith("Resets: "))).toBe(false);
          } finally {
            cleanup();
          }
        },
      ),
      { numRuns: 100 },
    );
  });
});
