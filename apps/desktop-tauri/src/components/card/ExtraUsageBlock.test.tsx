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
