import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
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

const NOW = new Date(2026, 9, 10, 15, 40).getTime();
const RESET_IN_2H59M30S = new Date(NOW + 2 * 3_600_000 + 59 * 60_000 + 30_000).toISOString();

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

afterEach(() => {
  vi.useRealTimers();
});

describe("ExtraUsageBlock reset line", () => {
  it("shows the countdown alone, without a second Resets prefix", () => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
    render(
      <ExtraUsageBlock
        providerId="claude"
        cost={cost({ resetsAt: RESET_IN_2H59M30S })}
        style="detailed"
        resetTimeRelative
      />,
    );
    expect(screen.getByText("Resets in 3h")).toHaveClass("card-extra__caption");
    expect(screen.queryByText(/^Resets:/)).toBeNull();
    expect(screen.queryByText(/Resets: /)).toBeNull();
  });

  it("hides the reset line in the compact style", () => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
    render(
      <ExtraUsageBlock
        providerId="claude"
        cost={cost({ resetsAt: RESET_IN_2H59M30S })}
        style="compact"
        resetTimeRelative
      />,
    );
    expect(screen.queryByText(/Resets/)).toBeNull();
  });

  it("reads the same absolute text as a quota row for the same resetsAt", () => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
    const resetsAt = new Date(2026, 9, 10, 18, 30).toISOString();
    const quota = render(
      <CardMetricRow
        title="Session"
        snap={makeRateWindow(37, { resetsAt })}
        lane="primary"
        providerId="claude"
        display={{ resetTimeRelative: false }}
      />,
    );
    const quotaText = quota.container
      .querySelector(".menu-metric__reset")
      ?.textContent?.replace(/\s+/g, " ")
      .trim();
    expect(quotaText).toBeTruthy();
    quota.unmount();

    render(
      <ExtraUsageBlock
        providerId="claude"
        cost={cost({ resetsAt })}
        style="detailed"
        resetTimeRelative={false}
      />,
    );
    expect(screen.getByText(quotaText!)).toHaveClass("card-extra__caption");
    expect(screen.queryByText(/^Resets:/)).toBeNull();
  });
});

describe("ExtraUsageBlock display currency", () => {
  // The display formatter follows the runtime locale, so build expectations with it.
  const usd = (amount: number) =>
    new Intl.NumberFormat(undefined, { style: "currency", currency: "USD" }).format(amount);

  afterEach(() => {
    currency.preferredCode = "AUTO";
    currency.rates = {};
  });

  function eurCost(overrides: Partial<CostSnapshotBridge> = {}): CostSnapshotBridge {
    return cost({
      used: 10,
      limit: 40,
      currencyCode: "EUR",
      currencySymbol: "€",
      formattedUsed: "€10.00",
      formattedLimit: "€40.00",
      ...overrides,
    });
  }

  it("converts a EUR cost to the preferred USD display currency", () => {
    currency.preferredCode = "USD";
    currency.rates = { EUR: 0.5 };
    const { container } = render(
      <ExtraUsageBlock providerId="claude" cost={eurCost()} style="detailed" resetTimeRelative={false} />,
    );
    expect(container.querySelector(".card-extra__spend")?.textContent).toContain(
      `${usd(20)} / ${usd(80)}`,
    );
    expect(screen.queryByText(/€/)).toBeNull();
  });

  it("keeps the original formatted string under AUTO", () => {
    currency.preferredCode = "AUTO";
    render(
      <ExtraUsageBlock providerId="claude" cost={eurCost()} style="detailed" resetTimeRelative={false} />,
    );
    expect(screen.getByText(/€10\.00 \/ €40\.00/)).toHaveClass("card-extra__spend");
  });

  it("converts the Mistral monthly spend caption to the preferred currency", () => {
    currency.preferredCode = "USD";
    currency.rates = { EUR: 0.5 };
    const { container } = render(
      <ExtraUsageBlock
        providerId="mistral"
        cost={eurCost({ limit: null, formattedLimit: null })}
        style="detailed"
        resetTimeRelative={false}
      />,
    );
    expect(container.querySelector(".card-extra__caption")?.textContent?.endsWith(usd(20))).toBe(true);
  });

  it("keeps the Mistral caption in the cost currency under AUTO", () => {
    currency.preferredCode = "AUTO";
    const { container } = render(
      <ExtraUsageBlock
        providerId="mistral"
        cost={eurCost({ limit: null, formattedLimit: null })}
        style="detailed"
        resetTimeRelative={false}
      />,
    );
    expect(container.querySelector(".card-extra__caption")?.textContent).toMatch(/€10\.00$/);
  });

  it("keeps Codex credits unitless under a display currency", () => {
    currency.preferredCode = "USD";
    currency.rates = { EUR: 0.5 };
    render(
      <ExtraUsageBlock
        providerId="codex"
        cost={eurCost({ used: 125.5, limit: null, formattedLimit: null, period: "Credits", formattedUsed: "€125.50" })}
        style="detailed"
        resetTimeRelative={false}
      />,
    );
    expect(screen.getByText(/125\.5$/)).toHaveClass("card-extra__inline-value");
    expect(screen.queryByText(/125\.50/)).toBeNull();
  });

  it("keeps Quota unchanged under a display currency", () => {
    currency.preferredCode = "USD";
    currency.rates = { EUR: 0.5 };
    render(
      <ExtraUsageBlock
        providerId="claude"
        cost={cost({ used: 120.4, limit: 500, currencyCode: "Quota", formattedUsed: "120", formattedLimit: "500" })}
        style="detailed"
        resetTimeRelative={false}
      />,
    );
    expect(screen.getByText(/120 \/ 500$/)).toHaveClass("card-extra__spend");
  });
});
