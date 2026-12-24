import { makeRateWindow as rateWindow } from "../../../../test/fixtures";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ProviderDetail } from "../../../../types/bridge";
import { MenuBarMetricSection } from "./MenuBarMetricSection";
import { makeRateWindow } from "../../../../test/fixtures";

function provider(extra = true): ProviderDetail {
  return {
    id: "copilot",
    displayName: "GitHub Copilot",
    enabled: true,
    autoResumeAfterQuotaReset: false,
    autoResumeSupported: false,
    optionalDetailsSupported: false,
    optionalDetailsEnabled: false,
    email: null,
    plan: null,
    authType: null,
    sourceLabel: null,
    organization: null,
    lastUpdated: null,
    session: null,
    weekly: null,
    modelSpecific: null,
    tertiary: null,
    primaryLabel: null,
    secondaryLabel: null,
    tertiaryLabelKey: null,
    monthlyPlanWindowId: null,
    tokensPerMinuteMetric: false,
    namedExtraMetrics: [],
    primaryMetricLabel: null,
    extraRateWindows: extra
      ? [{ id: "additional_budget", title: "Additional Budget", window: makeRateWindow(42), fallbackLane: false }]
      : [],
    usageItems: [],
    hiddenUsageItemIds: [],
    inventory: [],
    displayDetails: [],
    subscription: null,
    cost: null,
    pace: null,
    lastError: null,
    errorState: null,
    dashboardUrl: null,
    statusPageUrl: null,
    buyCreditsUrl: null,
    hasSnapshot: true,
    usageSource: null,
    cookieSource: null,
    region: null,
    manualCookieMissing: false,
    acceptsManualUserAgent: false,
    cookieSignInSupported: false,
    windowPaces: [],
  };
}

function mistral(observed = true): ProviderDetail {
  return {
    ...provider(false),
    id: "mistral",
    displayName: "Mistral",
    primaryMetricLabel: "Included API",
    monthlyPlanWindowId: "mistral-monthly-plan",
    session: observed ? makeRateWindow(2) : null,
    extraRateWindows: observed
      ? [{ id: "mistral-monthly-plan", title: "Monthly Plan", window: makeRateWindow(42), fallbackLane: false }]
      : [],
    hasSnapshot: observed,
  };
}

function optionNames() {
  return screen.getAllByRole("option").map((option) => option.textContent);
}

describe("MenuBarMetricSection", () => {
  it("renders the provider-declared tertiary label key before observation", () => {
    const base = provider(false);
    base.id = "opencodego";
    base.displayName = "OpenCode Go";
    base.tertiary = null;
    base.tertiaryLabelKey = "ProviderMonthly";
    const onChange = vi.fn();
    const { rerender } = render(
      <MenuBarMetricSection
        provider={base}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={onChange}
      />,
    );

    expect(screen.getByRole("option", { name: "ProviderMonthly" })).toBeInTheDocument();
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "tertiary" } });
    expect(onChange).toHaveBeenCalledWith({
      providerMetrics: { opencodego: "tertiary" },
    });

    const observed = { ...base, tertiary: makeRateWindow(37) };
    rerender(
      <MenuBarMetricSection
        provider={observed}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(screen.getByRole("option", { name: "ProviderMonthly" })).toBeInTheDocument();
  });

  it("keeps the generic tertiary label when no provider key is declared", () => {
    const base = provider(false);
    base.tertiary = makeRateWindow(37);

    render(
      <MenuBarMetricSection
        provider={base}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(screen.getByRole("option", { name: "DetailWindowTertiary" })).toBeInTheDocument();
  });

  it("offers extra usage when a provider has extra rate windows", () => {
    const onChange = vi.fn();
    render(
      <MenuBarMetricSection
        provider={provider()}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={onChange}
      />,
    );

    fireEvent.change(screen.getByRole("combobox"), { target: { value: "extraUsage" } });

    expect(screen.getByRole("option", { name: "ExtraUsage" })).toBeInTheDocument();
    expect(onChange).toHaveBeenCalledWith({
      providerMetrics: { copilot: "extraUsage" },
    });
    expect(screen.queryByRole("option", { name: "MetricMonthlyPlan" })).toBeNull();
  });

  it("offers Included API and Monthly Plan for a provider plan window", () => {
    const onChange = vi.fn();
    render(
      <MenuBarMetricSection
        provider={mistral()}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={onChange}
      />,
    );

    // Upstream 0.70.0: Automatic, Included API and Monthly Plan only. The
    // plan window does not add a separate Extra usage choice.
    expect(optionNames()).toEqual(["Automatic", "Included API", "MetricMonthlyPlan"]);
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "monthlyPlan" } });
    expect(onChange).toHaveBeenCalledWith({
      providerMetrics: { mistral: "monthlyPlan" },
    });
  });

  it("offers Monthly Plan before the first Mistral snapshot", () => {
    render(
      <MenuBarMetricSection
        provider={mistral(false)}
        providerMetrics={{ mistral: "monthlyPlan" }}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(optionNames()).toEqual(["Automatic", "Included API", "MetricMonthlyPlan"]);
    expect(screen.getByRole("combobox")).toHaveValue("monthlyPlan");
  });

  it("keeps a saved choice the provider no longer offers readable", () => {
    render(
      <MenuBarMetricSection
        provider={mistral()}
        providerMetrics={{ mistral: "extraUsage" }}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(optionNames()).toEqual([
      "Automatic",
      "Included API",
      "MetricMonthlyPlan",
      "ExtraUsage",
    ]);
    expect(screen.getByRole("combobox")).toHaveValue("extraUsage");
  });

  it("offers Tokens/min only for providers that report throughput", () => {
    const onChange = vi.fn();
    const openai: ProviderDetail = {
      ...provider(false),
      id: "openaiapi",
      displayName: "OpenAI API",
      tokensPerMinuteMetric: true,
    };
    const { rerender } = render(
      <MenuBarMetricSection
        provider={openai}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={onChange}
      />,
    );

    expect(optionNames()).toEqual(["Automatic", "ProviderSessionLabel", "MetricTokensPerMinute"]);
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "tokensPerMinute" } });
    expect(onChange).toHaveBeenCalledWith({
      providerMetrics: { openaiapi: "tokensPerMinute" },
    });

    rerender(
      <MenuBarMetricSection
        provider={provider()}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );
    expect(screen.queryByRole("option", { name: "MetricTokensPerMinute" })).toBeNull();
  });

  it("offers a declared named allowance before the first refresh and saves it", () => {
    const onChange = vi.fn();
    const cursor: ProviderDetail = {
      ...provider(false),
      id: "cursor",
      displayName: "Cursor",
      hasSnapshot: false,
      namedExtraMetrics: [{ id: "cursor-grok-bot", label: "Grok Bot" }],
    };
    render(
      <MenuBarMetricSection
        provider={cursor}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={onChange}
      />,
    );

    expect(optionNames()).toEqual([
      "Automatic",
      "ProviderSessionLabel",
      "ExtraUsage",
      "Grok Bot",
    ]);
    fireEvent.change(screen.getByRole("combobox"), {
      target: { value: "extra:cursor-grok-bot" },
    });
    expect(onChange).toHaveBeenCalledWith({
      providerMetrics: { cursor: "extra:cursor-grok-bot" },
    });
  });

  it("localizes a generic named allowance title", () => {
    const perplexity: ProviderDetail = {
      ...provider(false),
      id: "perplexity",
      displayName: "Perplexity",
      hasSnapshot: false,
      namedExtraMetrics: [{ id: "org-credits", label: "Organization" }],
    };
    render(
      <MenuBarMetricSection
        provider={perplexity}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(screen.getByRole("option", { name: "DevinOrganizationLabel" })).toHaveValue(
      "extra:org-credits",
    );
  });

  it("offers a live named allowance by name instead of as Extra usage", () => {
    const perplexity: ProviderDetail = {
      ...provider(false),
      id: "perplexity",
      displayName: "Perplexity",
      namedExtraMetrics: [{ id: "org-credits", label: "Organization" }],
      extraRateWindows: [
        { id: "org-credits", title: "Organization", window: makeRateWindow(88), fallbackLane: false },
      ],
    };
    render(
      <MenuBarMetricSection
        provider={perplexity}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(optionNames()).toEqual(["Automatic", "ProviderSessionLabel", "DevinOrganizationLabel"]);
  });

  it("keeps Extra usage for Cursor next to its live named allowance", () => {
    const cursor: ProviderDetail = {
      ...provider(false),
      id: "cursor",
      displayName: "Cursor",
      namedExtraMetrics: [{ id: "cursor-grok-bot", label: "Grok Bot" }],
      extraRateWindows: [
        { id: "cursor-grok-bot", title: "Grok Bot", window: makeRateWindow(30), fallbackLane: false },
        { id: "cursor-on-demand", title: "On-Demand", window: makeRateWindow(10), fallbackLane: false },
      ],
    };
    render(
      <MenuBarMetricSection
        provider={cursor}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(optionNames()).toEqual(["Automatic", "ProviderSessionLabel", "ExtraUsage", "Grok Bot"]);
  });

  it("selects a saved named allowance and keeps a retired one readable", () => {
    const cursor: ProviderDetail = {
      ...provider(false),
      id: "cursor",
      displayName: "Cursor",
      namedExtraMetrics: [{ id: "cursor-grok-bot", label: "Grok Bot" }],
    };
    const { rerender } = render(
      <MenuBarMetricSection
        provider={cursor}
        providerMetrics={{ cursor: "extra:cursor-grok-bot" }}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );
    expect(screen.getByRole("combobox")).toHaveValue("extra:cursor-grok-bot");

    rerender(
      <MenuBarMetricSection
        provider={cursor}
        providerMetrics={{ cursor: "extra:cursor-retired" }}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );
    expect(screen.getByRole("combobox")).toHaveValue("extra:cursor-retired");
    expect(screen.getByRole("option", { name: "cursor-retired" })).toBeInTheDocument();
  });

  it("never offers another provider's named allowance", () => {
    render(
      <MenuBarMetricSection
        provider={provider()}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );
    expect(screen.queryByRole("option", { name: "Grok Bot" })).toBeNull();
  });

  it("hides the picker for Aixy, which offers only Automatic", () => {
    const aixy = provider();
    aixy.id = "aixy";
    aixy.displayName = "Aixy";
    aixy.weekly = rateWindow(40);
    const { container } = render(
      <MenuBarMetricSection
        provider={aixy}
        providerMetrics={{ aixy: "weekly" }}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(container.innerHTML).toBe("");
  });
it("offers the provider-declared lane labels in the metric picker", () => {
    const base = provider(false);
    base.id = "litellm";
    base.displayName = "LiteLLM";
    base.weekly = makeRateWindow(30);
    base.primaryLabel = "Fuel Pack";
    base.secondaryLabel = "Gemini Pro";

    render(
      <MenuBarMetricSection
        provider={base}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(screen.getByRole("option", { name: "Fuel Pack" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "Gemini Pro" })).toBeInTheDocument();
    expect(screen.queryByRole("option", { name: "ProviderSessionLabel" })).not.toBeInTheDocument();
    expect(screen.queryByRole("option", { name: "ProviderWeeklyLabel" })).not.toBeInTheDocument();
  });

it("keeps the generic metric labels when the provider declares none", () => {
    const base = provider(false);
    base.weekly = makeRateWindow(30);

    render(
      <MenuBarMetricSection
        provider={base}
        providerMetrics={{}}
        disabled={false}
        t={(key) => key}
        onChange={vi.fn()}
      />,
    );

    expect(screen.getByRole("option", { name: "Automatic" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "ProviderSessionLabel" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "ProviderWeeklyLabel" })).toBeInTheDocument();
  });

});
