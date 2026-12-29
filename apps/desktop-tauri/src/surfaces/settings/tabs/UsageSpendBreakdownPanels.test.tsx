import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { SpendModelRow } from "../../../types/bridge";
import type { LocaleKey } from "../../../i18n/keys";
import type { SpendProviderGroup } from "../../../lib/usageSpendBreakdown";
import { UsageSpendProviderGroups } from "./UsageSpendProviderGroups";

const t = (key: LocaleKey) => key;

const models: SpendModelRow[] = Array.from({ length: 8 }, (_, index) => ({
  model: `model-${index + 1}`,
  costUsd: 8 - index,
  inputTokens: 10,
  outputTokens: 0,
  cacheReadTokens: 0,
  totalTokens: 10,
  customPricing: false,
}));

describe("UsageSpendProviderGroups", () => {
  const groups: SpendProviderGroup[] = [{ providerId: "codex", displayName: "Codex", costUsd: 36, totalTokens: 80, costIsPartial: false, hasPartialModelHistory: true, models }];

  it("shows six models per provider, expands, and collapses the group", () => {
    render(<UsageSpendProviderGroups groups={groups} caption="Models for: Last 30 days" t={t} />);
    expect(screen.getByText("Models for: Last 30 days")).toBeTruthy();
    expect(screen.getByText("Codex")).toBeTruthy();
    expect(screen.getByText("UsageSpendPartialModelBreakdown")).toBeTruthy();
    expect(screen.queryByText("model-7")).toBeNull();
    expect(screen.getByText("model-6")).toBeTruthy();

    fireEvent.click(screen.getByText(/UsageSpendShowAll/));
    expect(screen.getByText("model-8")).toBeTruthy();
    fireEvent.click(screen.getByText("UsageSpendShowLess"));
    expect(screen.queryByText("model-8")).toBeNull();

    const header = screen.getByRole("button", { expanded: true });
    fireEvent.click(header);
    expect(screen.queryByText("model-1")).toBeNull();
    expect(header.getAttribute("aria-expanded")).toBe("false");
  });

  it("shows the empty state without groups", () => {
    render(<UsageSpendProviderGroups groups={[]} caption="Models for: Last 30 days" t={t} />);
    expect(screen.getByText("UsageSpendNoModels")).toBeTruthy();
  });
});
