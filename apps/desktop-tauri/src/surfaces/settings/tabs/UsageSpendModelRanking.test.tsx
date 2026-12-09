import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { LocaleKey } from "../../../i18n/keys";
import type { SpendModelCurrencyGroup } from "../../../types/bridge";
import { UsageSpendModelRanking, spendModelShareText } from "./UsageSpendModelRanking";

const t = (key: LocaleKey) => key;

function group(count: number, overrides: Partial<SpendModelCurrencyGroup> = {}): SpendModelCurrencyGroup {
  return {
    currency: "USD",
    basis: "cost",
    partial: false,
    modelCount: count,
    collapsedRowCount: count > 6 ? 5 : count,
    rows: Array.from({ length: count }, (_, index) => ({
      providerId: "claude",
      providerName: "Claude",
      model: `model-${index + 1}`,
      costUsd: 10 - index,
      totalTokens: 100,
      share: 1 / count,
    })),
    ...overrides,
  };
}

describe("UsageSpendModelRanking", () => {
  it("formats shares and keeps small shares visible", () => {
    expect(spendModelShareText(0.6)).toBe("60%");
    expect(spendModelShareText(0.004)).toBe("0.4%");
  });

  it("collapses long lists to the Rust-provided count and expands on demand", () => {
    render(<UsageSpendModelRanking group={group(7)} t={t} />);
    expect(screen.getAllByRole("listitem")).toHaveLength(5);
    fireEvent.click(screen.getByRole("button", { name: "UsageSpendShowAll (7)" }));
    expect(screen.getAllByRole("listitem")).toHaveLength(7);
  });

  it("shows short lists without an expand control", () => {
    render(<UsageSpendModelRanking group={group(6)} t={t} />);
    expect(screen.getAllByRole("listitem")).toHaveLength(6);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("uses the shared secondary button for Show all", () => {
    render(<UsageSpendModelRanking group={group(7)} t={t} />);
    expect(screen.getByRole("button", { name: "UsageSpendShowAll (7)" }).className).toBe(
      "credential-btn credential-btn--secondary",
    );
  });

  it("labels token counts with a unit when the group has no basis", () => {
    render(
      <UsageSpendModelRanking
        group={group(3, {
          basis: null,
          rows: [
            { providerId: "claude", providerName: "Claude", model: "priced", costUsd: 1.5, totalTokens: 100, share: null },
            { providerId: "codex", providerName: "Codex", model: "unpriced", costUsd: null, totalTokens: 500, share: null },
            { providerId: "codex", providerName: "Codex", model: "unknown", costUsd: null, totalTokens: null, share: null },
          ],
        })}
        t={t}
      />,
    );
    expect(screen.getByText("$1.50")).toBeTruthy();
    expect(screen.getByText("500 UsageSpendTokens")).toBeTruthy();
    expect(screen.getByText("—")).toBeTruthy();
  });

  it("draws no shares or bars for a partial group", () => {
    const { container } = render(
      <UsageSpendModelRanking group={group(2, { partial: true, rows: group(2).rows.map((row) => ({ ...row, share: null })) })} t={t} />,
    );
    expect(screen.getByText("UsageSpendPartialModelBreakdown", { exact: false })).toBeTruthy();
    expect(container.querySelectorAll("progress")).toHaveLength(0);
  });
});
