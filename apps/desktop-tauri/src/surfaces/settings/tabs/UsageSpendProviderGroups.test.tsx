import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { buildSpendProviderRowGroups, type SpendProviderGroup } from "../../../lib/usageSpendBreakdown";
import type { SpendContract, SpendModelRow, UsageSpendRow } from "../../../types/bridge";
import { UsageSpendProviderGroups } from "./UsageSpendProviderGroups";

const t = (key: string) => key;

function model(name: string): SpendModelRow {
  return {
    model: name,
    costUsd: 1,
    inputTokens: 10,
    outputTokens: 5,
    cacheReadTokens: 0,
    totalTokens: 15,
    customPricing: false,
  };
}

function group(providerId: string, displayName: string, models: SpendModelRow[], extra: Partial<SpendProviderGroup> = {}): SpendProviderGroup {
  return {
    providerId,
    displayName,
    costUsd: 1,
    totalTokens: 15,
    costIsPartial: false,
    hasPartialModelHistory: false,
    models,
    ...extra,
  };
}

describe("UsageSpendProviderGroups brand rows", () => {
  it("shows the brand artwork in the provider heading", () => {
    const { container } = render(
      <UsageSpendProviderGroups groups={[group("claude", "Claude", [model("opus")])]} caption="caption" t={t} showHeading={false} />,
    );
    const header = container.querySelector("button");
    expect(header?.querySelector(".spend-provider-icon--brand")).not.toBeNull();
  });

  it("keeps model child rows monochrome", () => {
    const { container } = render(
      <UsageSpendProviderGroups
        groups={[group("claude", "Claude", [model("opus"), model("sonnet")])]}
        caption="caption"
        t={t}
        showHeading={false}
      />,
    );
    expect(container.querySelector(".spend-provider-icon--brand")).not.toBeNull();
    const childIcons = container.querySelectorAll(".usage-spend-provider__model .spend-provider-icon--monochrome");
    expect(childIcons).toHaveLength(2);
    expect(container.querySelectorAll(".usage-spend-provider__model .spend-provider-icon--brand")).toHaveLength(0);
  });

  it("hides the Models label for a single-model provider", () => {
    render(
      <UsageSpendProviderGroups groups={[group("claude", "Claude", [model("opus")])]} caption="caption" t={t} showHeading={false} />,
    );
    expect(screen.queryByText("UsageSpendModels")).toBeNull();
  });

  it("shows the Models label when a provider has several models", () => {
    render(
      <UsageSpendProviderGroups
        groups={[group("claude", "Claude", [model("opus"), model("sonnet")])]}
        caption="caption"
        t={t}
        showHeading={false}
      />,
    );
    expect(screen.getByText("UsageSpendModels")).not.toBeNull();
  });

  it("shows unknown model tokens as unknown, not zero", () => {
    render(
      <UsageSpendProviderGroups
        groups={[group("glm", "GLM", [{ ...model("glm-5"), inputTokens: null, outputTokens: null, cacheReadTokens: null, totalTokens: null }])]}
        caption="caption"
        t={t}
        showHeading={false}
      />,
    );
    expect(screen.getByText("UsageSpendUnknown")).not.toBeNull();
    expect(screen.queryByText(/^0\b/)).toBeNull();
  });

  it("keeps the Models label for partial single-model history", () => {
    render(
      <UsageSpendProviderGroups
        groups={[group("claude", "Claude", [model("opus")], { hasPartialModelHistory: true })]}
        caption="caption"
        t={t}
        showHeading={false}
      />,
    );
    expect(screen.getByText("UsageSpendModels")).not.toBeNull();
  });
});

describe("UsageSpendProviderGroups stale row", () => {
  it("builds the stale-as-of tooltip from the localized template", () => {
    const row = {
      providerId: "codex",
      displayName: "Codex",
      sevenDay: 1,
      thirtyDay: 2,
      sevenDayTokens: 10,
      thirtyDayTokens: 20,
      periodCost: 2,
      periodTokens: 20,
      currency: "USD",
      source: "local",
      includedInOverview: true,
      daily: [],
      refreshing: true,
      staleUpdatedAt: "2026-12-12 10:00",
    } as unknown as NonNullable<SpendProviderGroup["row"]>;
    const localized = (key: string) => (key === "UsageSpendStaleAsOf" ? "Veraltet seit {}" : key);
    const { container } = render(
      <UsageSpendProviderGroups
        groups={[group("codex", "Codex", [model("gpt-5")], { row })]}
        caption="caption"
        t={localized}
        showHeading={false}
      />,
    );
    expect(container.querySelector('[title="Veraltet seit 2026-12-12 10:00"]')).not.toBeNull();
  });
});

describe("UsageSpendProviderGroups partial local history", () => {
  it("shows the known subtotal with ≥ in the Grok header", () => {
    const row: UsageSpendRow = {
      providerId: "grok",
      displayName: "Grok",
      sevenDay: null,
      thirtyDay: null,
      sevenDayTokens: null,
      thirtyDayTokens: null,
      periodCost: null,
      periodTokens: 1000,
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
    const contract = {
      providerId: "codex",
      priceCoverage: { priced: 0, unpriced: 0, unmetered: 0, estimated: 0 },
      historyCoverageEstablished: true,
      models: [],
    } as unknown as SpendContract;
    render(
      <UsageSpendProviderGroups
        groups={buildSpendProviderRowGroups([row], contract)}
        caption="caption"
        t={t}
        showHeading={false}
      />,
    );
    expect(screen.getByText(/≥\$5\.00/)).not.toBeNull();
  });
});

describe("UsageSpendProviderGroups duplicate model names", () => {
  it("renders two model rows with the same name without a duplicate-key warning", () => {
    const errors = vi.spyOn(console, "error").mockImplementation(() => {});
    try {
      const { container } = render(
        <UsageSpendProviderGroups
          groups={[group("codex", "Codex", [model("gpt-5"), model("gpt-5")])]}
          caption="caption"
          t={t}
          showHeading={false}
        />,
      );
      expect(container.querySelectorAll(".usage-spend-provider__model")).toHaveLength(2);
      const keyWarnings = errors.mock.calls.filter((args) => String(args[0]).includes("same key"));
      expect(keyWarnings).toHaveLength(0);
    } finally {
      errors.mockRestore();
    }
  });
});
