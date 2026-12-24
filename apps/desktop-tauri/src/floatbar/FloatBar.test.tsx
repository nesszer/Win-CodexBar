import { act, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const tauriMocks = vi.hoisted(() => ({
  getCachedProviders: vi.fn(),
  getProviderChartData: vi.fn(),
  getProviderLocalUsageSummary: vi.fn(),
  refreshProviders: vi.fn(),
  refreshProvidersIfStale: vi.fn(),
  getSettingsSnapshot: vi.fn(),
  updateSettings: vi.fn(),
  getLocaleStrings: vi.fn(),
  setUiLanguage: vi.fn(),
}));

const eventMocks = vi.hoisted(() => ({
  listen: vi.fn(),
}));

const windowMocks = vi.hoisted(() => ({
  getCurrentWindow: vi.fn(() => ({
    startDragging: vi.fn().mockResolvedValue(undefined),
  })),
}));

const coreMocks = vi.hoisted(() => ({
  invoke: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../lib/tauri", () => tauriMocks);
vi.mock("@tauri-apps/api/event", () => eventMocks);
vi.mock("@tauri-apps/api/window", () => windowMocks);
vi.mock("@tauri-apps/api/core", () => coreMocks);

import FloatBar from "./FloatBar";
import { LocaleProvider } from "../i18n/LocaleProvider";
import { buildBundle } from "../test/localeHarness";
import { makeSettings } from "../test/fixtures";
import type {
  BootstrapState,
  ProviderUsageSnapshot,
  RateWindowSnapshot,
  SettingsSnapshot,
} from "../types/bridge";

const SESSION = 5 * 60;
const WEEK = 7 * 24 * 60;

type RateWindowOptions = {
  exhausted?: boolean;
  informational?: boolean;
  resetsAt?: string | null;
  resetDescription?: string | null;
  descriptionIsDetail?: boolean;
  windowMinutes?: number | null;
};

function rateWindow(
  used: number,
  opts: RateWindowOptions = {},
): RateWindowSnapshot {
  return {
    usedPercent: used,
    remainingPercent: 100 - used,
    windowMinutes: opts.windowMinutes ?? null,
    resetsAt: opts.resetsAt ?? null,
    resetDescription: opts.resetDescription ?? null,
    isExhausted: opts.exhausted ?? false,
    isInformational: opts.informational ?? false,
    descriptionIsDetail: opts.descriptionIsDetail ?? false,
    reservePercent: null,
    reserveDescription: null,
    reserveWillLastToReset: false,
    reserveEtaSeconds: null,
    pace: null,
    monthlyLimitBlock: null,
  };
}

function snapshot(
  id: string,
  display: string,
  used: number,
  opts: {
    exhausted?: boolean;
    error?: string | null;
    errorState?: ProviderUsageSnapshot["errorState"];
    resetsAt?: string | null;
    resetDescription?: string | null;
    descriptionIsDetail?: boolean;
    informational?: boolean;
    windowMinutes?: number | null;
    secondary?: {
      used: number;
      exhausted?: boolean;
      informational?: boolean;
      resetsAt?: string | null;
      resetDescription?: string | null;
      windowMinutes?: number | null;
    };
    selected?: {
      used: number;
      exhausted?: boolean;
      informational?: boolean;
      resetsAt?: string | null;
      resetDescription?: string | null;
    };
  } = {},
): ProviderUsageSnapshot {
  const primary = rateWindow(used, opts);
  const secondary = opts.secondary
    ? rateWindow(opts.secondary.used, opts.secondary)
    : null;
  const selectedMetric = opts.selected
    ? rateWindow(opts.selected.used, opts.selected)
    : primary.isInformational && secondary && !secondary.isInformational
      ? secondary
      : primary;

  return {
    providerId: id,
    displayName: display,
    primary,
    selectedMetric,
    secondary,
    modelSpecific: null,
    tertiary: null,
    extraRateWindows: [],
    cost: null,
    planName: null,
    accountEmail: null,
    sourceLabel: "auto",
    updatedAt: "2026-05-15T00:00:00Z",
    error: opts.error ?? null,
    errorState: opts.errorState ?? "ready",
    pace: null,
    accountOrganization: null,
    trayStatusLabel: null,
    primaryLabel: null,
    secondaryLabel: null,
    tertiaryLabel: null,
    accountLabel: null,
    subscription: null,
    hasSuccessfulClaudeCliQuota: false,
    fetchDurationMs: null,
    wayfinderUsage: null,
  };
}

function settings(overrides: Partial<SettingsSnapshot> = {}): SettingsSnapshot {
  return makeSettings({
    enabledProviders: ["claude", "codex"],
    refreshIntervalSecs: 300,
    adaptiveRefresh: false,
    refreshAllProvidersOnMenuOpen: false,
    statusChecksEnabled: true,
    lowPowerMode: false,
    startAtLogin: false,
    startMinimized: false,
    showNotifications: true,
    soundEnabled: true,
    notificationSoundTheme: "windows",
    notificationSoundPaths: {
      predictiveWarning: null,
      highUsage: null,
      criticalUsage: null,
      exhausted: null,
      statusIssue: null,
      sessionDepleted: null,
      sessionRestored: null,
    },
    highUsageThreshold: 70,
    criticalUsageThreshold: 90,
    predictivePaceWarningEnabled: false,
    predictivePaceWarningLeadHours: 0,
    credentialExpiryNotificationsEnabled: false,
    trayIconMode: "single",
    switcherShowsIcons: true,
    menuBarShowsHighestUsage: false,
    menuBarShowsPercent: false,
    menuBarIconStyle: "bars",
    mergedOverviewSelectedProviders: [],
    mergedOverviewAllAccounts: false,
    quotaWarningMarkersVisible: true,
    workdayTickStyle: "subtle",
    menuBarColorPace: false,
    menuBarColorByProvider: false,
    menuBarPaceReservePositive: false,
    providersSortedAlphabetically: false,
    showAsUsed: true,
    showAllTokenAccountsInMenu: false,
    enableAnimations: true,
    resetTimeRelative: true,
    showResetWhenExhausted: false,
    menuBarDisplayMode: "detailed",
    overviewLayout: "detailed",
    hidePersonalInfo: false,
    updateChannel: "stable",
    autoDownloadUpdates: false,
    installUpdatesOnQuit: false,
    globalShortcut: "Ctrl+Shift+U",
    switcherShortcuts: {},
    codexCustomSessionsDirs: [],
    antigravityAdditionalProfileHomes: [],
    uiLanguage: "english",
    uiLanguageFollowsSystem: false,
    theme: "dark",
    windowScalePercent: 125,
    trayScalePercent: 100,
    trayPanelStyle: "modern",
    trayPanelWidth: 310,
    trayPanelAlwaysOnTop: false,
    trayPanelMovable: false,
    trayPanelKeepHeight: false,
    powertoysStatusPipeEnabled: false,
    shareUsageWithCli: false,
    errorReportingEnabled: false,
    errorReportingPrompted: false,
    claudeAvoidKeychainPrompts: false,
    codexSparkUsageVisible: true,
    disableKeychainAccess: false,
    providerMetrics: {},
    floatBarEnabled: true,
    floatBarOpacity: 80,
    floatBarScale: 100,
    floatBarOrientation: "horizontal",
    floatBarStyle: "floating",
    floatBarClickThrough: false,
    floatBarProviderIds: [],
    floatBarDarkText: false,
    floatBarShowResetInline: false,
    floatBarShowCost: false,
    floatBarShowWeekly: false,
    floatBarUseProviderOrder: false,
    claudeDailyRoutinesUsageVisible: true,
    claudeAllowReadingClaudeCodeCredentials: false,
    alibabaTokenPlanRegion: "cn",
    weeklyProgressWorkDays: null,
    costSummaryDisplayStyle: "compact",
    providerAccentColors: {},
    ...overrides,
  });
}

function bootstrap(settingsOverrides: Partial<SettingsSnapshot> = {}): BootstrapState {
  return {
    contractVersion: "v1",
    providers: [],
    settings: settings(settingsOverrides),
  };
}

function renderFloatBar(state: BootstrapState) {
  return render(
    <LocaleProvider>
      <FloatBar state={state} />
    </LocaleProvider>,
  );
}

describe("FloatBar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    tauriMocks.refreshProviders.mockResolvedValue(undefined);
    tauriMocks.refreshProvidersIfStale.mockResolvedValue(undefined);
    tauriMocks.getProviderLocalUsageSummary.mockResolvedValue(null);
    tauriMocks.getLocaleStrings.mockResolvedValue(
      buildBundle({
        ResetsInHoursMinutes: "Resets in {}h {}m",
        ResetsInDaysHours: "Resets in {}d {}h",
        ResetsInHoursOnly: "Resets in {}h",
        ProviderTextNoActiveSession: "No active 5h session",
        ProviderTextApiRate: "{} API-rate",
        ProviderTextNoBudgetSet: "No budget set",
        TrayResetsDueNow: "Resetting",
        PanelToday: "Today",
        PanelUsedSuffix: "used",
        OverviewSpendEstimate: "Estimate",
        ProviderIssueAuthRequired: "Sign-in required",
        ProviderIssueSessionExpired: "Session expired",
        ProviderIssueLocalRuntimeOffline: "Local runtime offline",
        ProviderIssueUnknown: "Usage unavailable",
        CostPeriodShortMonthToDate: "MTD",
        CostPeriodShortDays: "{}d",
        FloatBarNoProviders: "No providers",
        FloatBarRemainingSuffix: "remaining",
        PanelLeftSuffix: "left",
      }),
    );
    eventMocks.listen.mockResolvedValue(() => {});
  });

  it("renders a pill per enabled provider, sorted by usage descending", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 20),
      snapshot("codex", "Codex", 75),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowCost: true }),
    );

    const { container } = renderFloatBar(bootstrap());
    await waitFor(() => {
      const pills = container.querySelectorAll(".floatbar__pill");
      expect(pills.length).toBe(2);
    });

    const titles = Array.from(container.querySelectorAll(".floatbar__pill")).map(
      (el) => el.getAttribute("title") ?? "",
    );
    // Highest used (codex, 75%) shows first; display follows showAsUsed.
    expect(titles[0]).toMatch(/Codex: 75% used/);
    expect(titles[1]).toMatch(/Claude: 20% used/);
  });

  it("keeps the provider order instead of sorting by usage when enabled", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 75),
      snapshot("claude", "Claude", 20),
    ]);
    const overrides = { floatBarUseProviderOrder: true, providerOrder: ["claude", "codex"] };
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings(overrides));

    const { container } = renderFloatBar(bootstrap(overrides));
    await waitFor(() => {
      expect(container.querySelectorAll(".floatbar__pill").length).toBe(2);
    });

    const titles = Array.from(container.querySelectorAll(".floatbar__pill")).map(
      (el) => el.getAttribute("title") ?? "",
    );
    expect(titles[0]).toMatch(/Claude: 20% used/);
    expect(titles[1]).toMatch(/Codex: 75% used/);
  });

  it("uses the selected session window when a weekly window is available", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 20, { secondary: { used: 90 } }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ providerMetrics: { claude: "session" } }),
    );

    const { container } = renderFloatBar(
      bootstrap({ providerMetrics: { claude: "session" } }),
    );
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toContain(
        "Claude: 20% used",
      );
    });
  });

  it("uses the selected weekly window in the floating bar", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 0, {
        informational: true,
        secondary: { used: 37 },
        selected: { used: 37 },
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ providerMetrics: { codex: "weekly" } }),
    );

    const { container } = renderFloatBar(
      bootstrap({ providerMetrics: { codex: "weekly" } }),
    );
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toContain(
        "Codex: 37% used",
      );
    });
  });

  it("uses a real secondary window when the primary window is informational", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 10, {
        informational: true,
        secondary: {
          used: 80,
          resetsAt: null,
          resetDescription: "Resets in 2 hours",
        },
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowResetInline: true }),
    );

    const { container } = renderFloatBar(bootstrap({ floatBarShowResetInline: true }));
    await waitFor(() => {
      const pill = container.querySelector(".floatbar__pill");
      expect(pill?.getAttribute("title")).toContain("Claude: 80% used\nResets in 2h");
      expect(pill?.classList.contains("floatbar__pill--warn")).toBe(true);
      expect(container.querySelector(".floatbar__reset")?.textContent).toContain("2h");
    });
  });

  it("never shows a detail-backed description as reset text", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 13, {
        resetDescription: "34.07 EUR / 255.00 EUR · 220.93 EUR remaining",
        descriptionIsDetail: true,
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowResetInline: true }),
    );

    const { container } = renderFloatBar(bootstrap({ floatBarShowResetInline: true }));
    await waitFor(() => {
      const pill = container.querySelector(".floatbar__pill");
      expect(pill?.getAttribute("title")).toBe(
        "Claude: 13% used\n34.07 EUR / 255.00 EUR · 220.93 EUR remaining",
      );
      expect(container.querySelector(".floatbar__reset")).toBeNull();
    });
  });

  it("keeps an informational primary window when no secondary window is available", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 0, {
        informational: true,
        resetDescription: "No active 5h session",
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    const { container } = renderFloatBar(bootstrap());
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toBe(
        "Claude: No active 5h session",
      );
    });
  });

  it("keeps an informational primary window when the secondary window is informational", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 0, {
        informational: true,
        resetDescription: "No active 5h session",
        secondary: { used: 90, informational: true, resetDescription: "Weekly unavailable" },
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    const { container } = renderFloatBar(bootstrap());
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toBe(
        "Claude: No active 5h session",
      );
    });
  });

  it("shows an informational metric's text instead of a percentage or reset wording", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("litellm", "LiteLLM", 0, {
        informational: true,
        resetDescription: "No budget set",
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ enabledProviders: ["litellm"], floatBarShowResetInline: true }),
    );

    const { container } = renderFloatBar(
      bootstrap({ enabledProviders: ["litellm"], floatBarShowResetInline: true }),
    );
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill")).not.toBeNull();
    });
    const pill = container.querySelector(".floatbar__pill");
    expect(pill?.getAttribute("title")).toBe("LiteLLM: No budget set");
    expect(pill?.querySelector(".floatbar__pct")?.textContent).toBe("No budget set");
    expect(pill?.textContent).not.toMatch(/%|Resets/);
    expect(pill?.querySelector(".floatbar__reset")).toBeNull();
    expect(pill?.classList.contains("floatbar__pill--ok")).toBe(true);
  });

  it("keeps the neutral tone for an informational metric in remaining mode", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("cursor", "Cursor", 100, {
        informational: true,
        resetDescription: "$12.40 API-rate",
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ enabledProviders: ["cursor"], showAsUsed: false }),
    );

    const { container } = renderFloatBar(
      bootstrap({ enabledProviders: ["cursor"], showAsUsed: false }),
    );
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill")).not.toBeNull();
    });
    const pill = container.querySelector(".floatbar__pill");
    expect(pill?.getAttribute("title")).toBe("Cursor: $12.40 API-rate");
    expect(pill?.classList.contains("floatbar__pill--ok")).toBe(true);
  });

  it("uses an em dash for an informational metric without text and keeps a timestamp reset", async () => {
    const resetsAt = new Date(Date.now() + (2 * 60 + 5) * 60_000).toISOString();
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 0, { informational: true, resetsAt }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    const { container } = renderFloatBar(bootstrap());
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toMatch(
        /^Codex: —\nResets in 2h \d+m$/,
      );
    });
    expect(container.querySelector(".floatbar__pct")?.textContent).toBe("—");
  });

  it("sorts providers by their selected rate window", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 90, {
        secondary: { used: 20 },
        selected: { used: 20 },
      }),
      snapshot("codex", "Codex", 50),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ providerMetrics: { claude: "weekly" } }),
    );

    const { container } = renderFloatBar(
      bootstrap({ providerMetrics: { claude: "weekly" } }),
    );
    await waitFor(() => {
      const titles = Array.from(container.querySelectorAll(".floatbar__pill")).map(
        (pill) => pill.getAttribute("title"),
      );
      expect(titles).toEqual(["Codex: 50% used", "Claude: 20% used"]);
    });
  });

  it("loads local cost summaries without using the foreground chart endpoint", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 75),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());
    tauriMocks.getProviderLocalUsageSummary.mockResolvedValue({
      todayCost: 1.25,
      thirtyDayCost: 12.5,
      thirtyDayTokens: 1000,
      periodCost: 12.5,
      periodTokens: 1000,
      reportingPeriod: "rolling:30",
      latestTokens: 200,
      topModel: "gpt-5",
      estimateNote: "Estimated from local logs",
      tokenCostUpdatedAtMs: 1234,
    });

    renderFloatBar(bootstrap({ floatBarShowCost: true }));

    await waitFor(() => {
      expect(tauriMocks.getProviderLocalUsageSummary).toHaveBeenCalledWith("codex");
    });
    expect(tauriMocks.getProviderChartData).not.toHaveBeenCalled();
  });

  it("marks displayed local cost as an estimate", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("codex", "Codex", 75)]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarShowCost: true }));
    tauriMocks.getProviderLocalUsageSummary.mockResolvedValue({
      todayCost: 1.25,
      thirtyDayCost: 12.5,
      thirtyDayTokens: 1000,
      periodCost: 12.5,
      periodTokens: 1000,
      reportingPeriod: "rolling:30",
      latestTokens: 200,
      topModel: "gpt-5",
      estimateNote: "Estimated from local logs",
      tokenCostUpdatedAtMs: 1234,
    });

    const { container } = renderFloatBar(bootstrap({ floatBarShowCost: true }));

    await waitFor(() => {
      expect(container.querySelector(".floatbar__cost-estimate")?.textContent).toBe(
        "Estimate",
      );
    });
    expect(container.querySelector(".floatbar__cost-pill")?.getAttribute("title")).toContain(
      "(Estimate)",
    );
  });

  it("shows the selected History window cost with its short label", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("codex", "Codex", 75)]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowCost: true, costReportingPeriod: "month-to-date" }),
    );
    tauriMocks.getProviderLocalUsageSummary.mockResolvedValue({
      todayCost: 1.25,
      // Fixed 30-day compat field stays different from the selected window.
      thirtyDayCost: 12.5,
      thirtyDayTokens: 1000,
      periodCost: 4.75,
      periodTokens: 300,
      reportingPeriod: "month-to-date",
      latestTokens: 200,
      topModel: "gpt-5",
      estimateNote: "Estimated from local logs",
      tokenCostUpdatedAtMs: 1234,
    });

    const { container } = renderFloatBar(
      bootstrap({ floatBarShowCost: true, costReportingPeriod: "month-to-date" }),
    );

    await waitFor(() => {
      const items = Array.from(container.querySelectorAll(".floatbar__cost-item")).map(
        (item) => item.textContent,
      );
      expect(items).toEqual(["Today$1.25", "MTD$4.75"]);
    });
    expect(container.textContent).not.toContain("$12.50");
  });

  it("prefixes a lower-bound cost with ≥ in the pill", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("codex", "Codex", 75)]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowCost: true, costReportingPeriod: "month-to-date" }),
    );
    tauriMocks.getProviderLocalUsageSummary.mockResolvedValue({
      todayCost: 1.25,
      thirtyDayCost: 12.5,
      thirtyDayTokens: 1000,
      periodCost: 4.75,
      periodTokens: 300,
      reportingPeriod: "month-to-date",
      latestTokens: 200,
      topModel: "gpt-5",
      estimateNote: "Estimated from local logs",
      tokenCostUpdatedAtMs: 1234,
      tokensAreLowerBound: true,
    });

    const { container } = renderFloatBar(
      bootstrap({ floatBarShowCost: true, costReportingPeriod: "month-to-date" }),
    );

    await waitFor(() => {
      const items = Array.from(container.querySelectorAll(".floatbar__cost-item")).map(
        (item) => item.textContent,
      );
      expect(items).toEqual(["Today≥$1.25", "MTD≥$4.75"]);
    });
    expect(container.querySelector(".floatbar__cost-pill")?.getAttribute("title")).toContain(
      "≥$1.25",
    );
  });

  it("marks only the period cost when only the period has unpriced requests", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("codex", "Codex", 75)]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowCost: true, costReportingPeriod: "month-to-date" }),
    );
    tauriMocks.getProviderLocalUsageSummary.mockResolvedValue({
      todayCost: 1.25,
      thirtyDayCost: 12.5,
      thirtyDayTokens: 1000,
      periodCost: 4.75,
      periodTokens: 300,
      reportingPeriod: "month-to-date",
      latestTokens: 200,
      topModel: "gpt-5",
      estimateNote: "Estimated from local logs",
      tokenCostUpdatedAtMs: 1234,
      periodUnpricedRequestCount: 1,
    });

    const { container } = renderFloatBar(
      bootstrap({ floatBarShowCost: true, costReportingPeriod: "month-to-date" }),
    );

    await waitFor(() => {
      const items = Array.from(container.querySelectorAll(".floatbar__cost-item")).map(
        (item) => item.textContent,
      );
      expect(items).toEqual(["Today$1.25", "MTD≥$4.75"]);
    });
    const title = container.querySelector(".floatbar__cost-pill")?.getAttribute("title");
    expect(title).toContain("Today $1.25");
    expect(title).toContain("MTD ≥$4.75");
  });

  it("does not scan local costs by default", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 75),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    renderFloatBar(bootstrap());

    await waitFor(() => {
      expect(tauriMocks.getCachedProviders).toHaveBeenCalled();
    });
    expect(tauriMocks.getProviderLocalUsageSummary).not.toHaveBeenCalled();
    expect(document.querySelector(".floatbar__cost-pill")).toBeNull();
  });

  it("uses a safe state label instead of a raw provider error", async () => {
    const raw = "legacy telemetry failed for https://private.example.test; cookie=super-secret";
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("gemini", "Gemini", 12, { error: raw, errorState: "unknown" }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ enabledProviders: ["gemini"] }));

    const { container } = renderFloatBar(bootstrap({ enabledProviders: ["gemini"] }));

    await waitFor(() => {
      const pill = container.querySelector(".floatbar__pill");
      expect(pill?.textContent).toContain("!");
      expect(pill?.querySelector(".floatbar__pct")?.getAttribute("aria-label")).toBe("Usage unavailable");
      expect(pill?.getAttribute("title")).toBe("Gemini: Usage unavailable");
      expect(pill?.textContent).not.toContain("super-secret");
      expect(pill?.getAttribute("title")).not.toContain("private.example.test");
    });
  });

  it("renders the sign-in label when the backend classifies needsAuthentication", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("copilot", "GitHub Copilot", 12, {
        error: "GitHub Copilot token not found. Sign in with GitHub.",
        errorState: "needsAuthentication",
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ enabledProviders: ["copilot"] }));

    const { container } = renderFloatBar(bootstrap({ enabledProviders: ["copilot"] }));

    await waitFor(() => {
      const pill = container.querySelector(".floatbar__pill");
      expect(pill?.textContent).toContain("!");
      expect(pill?.querySelector(".floatbar__pct")?.getAttribute("aria-label")).toBe("Sign-in required");
      expect(pill?.textContent).not.toContain("12%");
      expect(pill?.getAttribute("title")).toBe("GitHub Copilot: Sign-in required");
    });
  });

  it("can show remaining percentages when configured", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 20),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ showAsUsed: false }));

    const { container } = renderFloatBar(bootstrap({ showAsUsed: false }));

    await waitFor(() => {
      const title = container
        .querySelector(".floatbar__pill")
        ?.getAttribute("title");
      expect(title).toContain("Claude: 80% left");
    });
  });

  it("preserves the previous percentage space when a session expires", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("codex", "Codex", 100)]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ enabledProviders: ["codex"] }));
    const { container } = renderFloatBar(bootstrap({ enabledProviders: ["codex"] }));
    await waitFor(() => expect(container.querySelector(".floatbar__pct")?.textContent).toBe("100%"));
    const updated = eventMocks.listen.mock.calls.find(([name]) => name === "provider-updated")?.[1];
    await act(async () => {
      updated({ payload: snapshot("codex", "Codex", 0, { errorState: "expiredSession", error: "expired" }) });
    });
    await waitFor(() => {
      const pct = container.querySelector(".floatbar__pct");
      const placeholder = pct?.querySelector<HTMLElement>("span[aria-hidden]");
      expect(placeholder?.textContent).toBe("100%");
      expect(placeholder?.style.visibility).toBe("hidden");
      expect(pct?.getAttribute("aria-label")).toBe("Session expired");
      expect(pct?.querySelector(".floatbar__warning")?.textContent).toBe("!");
    });
  });

  it("keeps a percentage-sized placeholder after informational text", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 0, { informational: true, resetDescription: "Unlimited plan" }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ enabledProviders: ["codex"] }));
    const { container } = renderFloatBar(bootstrap({ enabledProviders: ["codex"] }));
    await waitFor(() => expect(container.querySelector(".floatbar__pct")?.textContent).toBe("Unlimited plan"));
    const updated = eventMocks.listen.mock.calls.find(([name]) => name === "provider-updated")?.[1];
    await act(async () => {
      updated({ payload: snapshot("codex", "Codex", 0, { errorState: "expiredSession", error: "expired" }) });
    });
    await waitFor(() => {
      const pct = container.querySelector(".floatbar__pct");
      expect(pct?.getAttribute("aria-label")).toBe("Session expired");
      expect(pct?.querySelector<HTMLElement>("span[aria-hidden]")?.textContent).toBe("0%");
    });
  });

  it("shows the session window and the weekly window beside it when enabled", async () => {
    const sessionReset = new Date(Date.now() + 4 * 60 * 60_000 + 42 * 60_000).toISOString();
    const weeklyReset = new Date(Date.now() + 5 * 24 * 60 * 60_000 + 18 * 60 * 60_000).toISOString();
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 16, {
        resetsAt: sessionReset,
        windowMinutes: SESSION,
        secondary: { used: 36, resetsAt: weeklyReset, windowMinutes: WEEK },
        selected: { used: 36, resetsAt: weeklyReset },
      }),
    ]);
    const overrides = { floatBarShowWeekly: true, floatBarShowResetInline: true };
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings(overrides));

    const { container } = renderFloatBar(bootstrap(overrides));

    await waitFor(() => {
      const percents = Array.from(container.querySelectorAll(".floatbar__pct")).map(
        (el) => el.textContent,
      );
      expect(percents).toEqual(["16%", "36%"]);
    });
    const resets = Array.from(container.querySelectorAll(".floatbar__reset-time")).map(
      (el) => el.textContent,
    );
    expect(resets[0]).toMatch(/^4h 4[12]m$/);
    expect(resets[1]).toMatch(/^5d 1[78]h$/);
    expect(container.querySelectorAll(".floatbar__divider")).toHaveLength(1);
    const title = container.querySelector(".floatbar__pill")?.getAttribute("title") ?? "";
    expect(title).toContain("Codex: 16% used");
    expect(title).toContain("Codex: 36% used");
  });

  it("takes the worse tone of the session and weekly windows", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 10, {
        windowMinutes: SESSION,
        secondary: { used: 95, windowMinutes: WEEK },
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarShowWeekly: true }));

    const { container } = renderFloatBar(bootstrap({ floatBarShowWeekly: true }));

    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill--crit")).not.toBeNull();
    });
  });

  it("keeps the single metric when the secondary lane is not a 7-day window", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 10, {
        windowMinutes: SESSION,
        secondary: { used: 60, windowMinutes: 30 * 24 * 60 },
        selected: { used: 10 },
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarShowWeekly: true }));

    const { container } = renderFloatBar(bootstrap({ floatBarShowWeekly: true }));

    await waitFor(() => {
      const percents = Array.from(container.querySelectorAll(".floatbar__pct")).map(
        (el) => el.textContent,
      );
      expect(percents).toEqual(["10%"]);
    });
    expect(container.querySelector(".floatbar__divider")).toBeNull();
  });

  it("keeps the single metric when the primary lane is not a 5-hour window", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("codex", "Codex", 10, {
        windowMinutes: 24 * 60,
        secondary: { used: 60, windowMinutes: WEEK },
        selected: { used: 60 },
      }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarShowWeekly: true }));

    const { container } = renderFloatBar(bootstrap({ floatBarShowWeekly: true }));

    await waitFor(() => {
      const percents = Array.from(container.querySelectorAll(".floatbar__pct")).map(
        (el) => el.textContent,
      );
      expect(percents).toEqual(["60%"]);
    });
    expect(container.querySelector(".floatbar__divider")).toBeNull();
  });

  it("falls back to the single metric when the weekly window is missing", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("claude", "Claude", 20)]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarShowWeekly: true }));

    const { container } = renderFloatBar(bootstrap({ floatBarShowWeekly: true }));

    await waitFor(() => {
      expect(container.querySelectorAll(".floatbar__pct")).toHaveLength(1);
    });
    expect(container.querySelector(".floatbar__divider")).toBeNull();
  });

  it("appends a Claude scoped weekly window (such as Fable) beside session and weekly", async () => {
    const claude = snapshot("claude", "Claude", 20, {
      windowMinutes: 5 * 60,
      secondary: { used: 60, windowMinutes: WEEK },
    });
    claude.extraRateWindows = [
      {
        id: "claude-weekly-scoped-claude-fable-5-promo",
        title: "Fable only",
        fallbackLane: false,
        window: rateWindow(7, {
          windowMinutes: WEEK,
          resetDescription: "Resets Sun 3:00 AM",
        }),
      },
    ];
    tauriMocks.getCachedProviders.mockResolvedValue([claude]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarShowWeekly: true }));

    const { container } = renderFloatBar(bootstrap({ floatBarShowWeekly: true }));

    await waitFor(() => {
      const percents = Array.from(container.querySelectorAll(".floatbar__pct")).map(
        (el) => el.textContent,
      );
      expect(percents).toEqual(["20%", "60%", "7%"]);
    });
    expect(container.querySelectorAll(".floatbar__divider")).toHaveLength(2);
    const pill = container.querySelector(".floatbar__pill");
    // Mocked `t("ClaudeScopedWeeklyLabel")` returns the key verbatim; real locale renders "Fable weekly".
    expect(pill?.getAttribute("title")).toContain("Claude (ClaudeScopedWeeklyLabel): 7%");
  });

  it("hides the Claude scoped weekly window when unchecked in Visible usage items", async () => {
    const claude = snapshot("claude", "Claude", 20, {
      windowMinutes: 5 * 60,
      secondary: { used: 60, windowMinutes: WEEK },
    });
    claude.extraRateWindows = [
      {
        id: "claude-weekly-scoped-claude-fable-5-promo",
        title: "Fable only",
        fallbackLane: false,
        window: rateWindow(7, {
          windowMinutes: WEEK,
          resetDescription: "Resets Sun 3:00 AM",
        }),
      },
    ];
    // Matches the persisted ID format emitted by `commands/usage_items.rs`.
    claude.hiddenUsageItemIds = ["metric:extra-claude-weekly-scoped-claude-fable-5-promo"];
    tauriMocks.getCachedProviders.mockResolvedValue([claude]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarShowWeekly: true }));

    const { container } = renderFloatBar(bootstrap({ floatBarShowWeekly: true }));

    await waitFor(() => {
      const percents = Array.from(container.querySelectorAll(".floatbar__pct")).map(
        (el) => el.textContent,
      );
      expect(percents).toEqual(["20%", "60%"]);
    });
    expect(container.querySelectorAll(".floatbar__divider")).toHaveLength(1);
  });

  it("picks the most constrained visible Claude scoped weekly model", async () => {
    const claude = snapshot("claude", "Claude", 20, {
      windowMinutes: 5 * 60,
      secondary: { used: 40, windowMinutes: WEEK },
    });
    claude.extraRateWindows = [
      {
        id: "claude-weekly-scoped-sonnet",
        title: "Sonnet only",
        fallbackLane: false,
        window: rateWindow(15, { windowMinutes: WEEK }),
      },
      {
        id: "claude-weekly-scoped-opus",
        title: "Opus only",
        fallbackLane: false,
        window: rateWindow(82, { windowMinutes: WEEK }),
      },
    ];
    tauriMocks.getCachedProviders.mockResolvedValue([claude]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarShowWeekly: true }));

    const { container } = renderFloatBar(bootstrap({ floatBarShowWeekly: true }));

    await waitFor(() => {
      const percents = Array.from(container.querySelectorAll(".floatbar__pct")).map(
        (el) => el.textContent,
      );
      expect(percents).toEqual(["20%", "40%", "82%"]);
    });
  });

  it("uses global extra-window warning thresholds for scoped weekly even when Weekly warnings are Off", async () => {
    const claude = snapshot("claude", "Claude", 10, {
      windowMinutes: 5 * 60,
      secondary: { used: 20, windowMinutes: WEEK },
    });
    claude.extraRateWindows = [
      {
        id: "claude-weekly-scoped-claude-fable-5-promo",
        title: "Fable only",
        fallbackLane: false,
        window: rateWindow(95, { windowMinutes: WEEK }),
      },
    ];
    const cfg = settings({
      floatBarShowWeekly: true,
      highUsageThreshold: 70,
      criticalUsageThreshold: 90,
      providerQuotaWarnings: {
        claude: {
          weekly: { enabled: false },
        },
      },
    });
    tauriMocks.getCachedProviders.mockResolvedValue([claude]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(cfg);

    const { container } = renderFloatBar(bootstrap(cfg));

    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill--crit")).not.toBeNull();
    });
  });

  it("suppresses only the scoped-weekly inline reset when it matches the Weekly reset instant", async () => {
    const sessionReset = "2026-12-12T15:00:00Z";
    const sharedWeeklyReset = "2026-12-13T11:00:00Z";
    const claude = snapshot("claude", "Claude", 20, {
      windowMinutes: 5 * 60,
      resetsAt: sessionReset,
      secondary: { used: 60, windowMinutes: WEEK, resetsAt: sharedWeeklyReset },
    });
    claude.extraRateWindows = [
      {
        id: "claude-weekly-scoped-claude-fable-5-promo",
        title: "Fable only",
        fallbackLane: false,
        window: rateWindow(7, {
          windowMinutes: WEEK,
          resetsAt: sharedWeeklyReset,
        }),
      },
    ];
    tauriMocks.getCachedProviders.mockResolvedValue([claude]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowWeekly: true, floatBarShowResetInline: true }),
    );

    const { container } = renderFloatBar(
      bootstrap({ floatBarShowWeekly: true, floatBarShowResetInline: true }),
    );

    await waitFor(() => {
      const segments = Array.from(container.querySelectorAll(".floatbar__segment"));
      expect(segments).toHaveLength(3);
      expect(segments[0].querySelector(".floatbar__reset")).not.toBeNull();
      expect(segments[1].querySelector(".floatbar__reset")).not.toBeNull();
      expect(segments[2].querySelector(".floatbar__reset")).toBeNull();
    });
  });

  it("keeps distinct Weekly and scoped-weekly resets even if their short labels match", async () => {
    const claude = snapshot("claude", "Claude", 20, {
      windowMinutes: 5 * 60,
      secondary: { used: 60, windowMinutes: WEEK, resetsAt: "2026-12-15T11:00:00Z" },
    });
    claude.extraRateWindows = [
      {
        id: "claude-weekly-scoped-claude-fable-5-promo",
        title: "Fable only",
        fallbackLane: false,
        window: rateWindow(7, {
          windowMinutes: WEEK,
          resetsAt: "2026-12-15T11:20:00Z",
        }),
      },
    ];
    tauriMocks.getCachedProviders.mockResolvedValue([claude]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowWeekly: true, floatBarShowResetInline: true }),
    );

    const { container } = renderFloatBar(
      bootstrap({ floatBarShowWeekly: true, floatBarShowResetInline: true }),
    );

    await waitFor(() => {
      const segments = Array.from(container.querySelectorAll(".floatbar__segment"));
      expect(segments).toHaveLength(3);
      expect(segments[1].querySelector(".floatbar__reset")).not.toBeNull();
      expect(segments[2].querySelector(".floatbar__reset")).not.toBeNull();
    });
  });

  it("shows a declared balance text in place of the percentage", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      {
        ...snapshot("deepseek", "DeepSeek", 0, { resetDescription: "¥231.01" }),
        balanceText: "¥231.01",
      },
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ enabledProviders: ["deepseek"] }));
    const { container } = renderFloatBar(bootstrap({ enabledProviders: ["deepseek"] }));
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pct")?.textContent).toBe("¥231.01");
      expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toBe(
        "DeepSeek: ¥231.01",
      );
    });
  });

  it("keeps the critical tone for an exhausted balance", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      {
        ...snapshot("deepseek", "DeepSeek", 100, { resetDescription: "¥0.00 - add credits", exhausted: true }),
        balanceText: "¥0.00 - add credits",
      },
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ enabledProviders: ["deepseek"] }));
    const { container } = renderFloatBar(bootstrap({ enabledProviders: ["deepseek"] }));
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pct")?.textContent).toBe("¥0.00 - add credits");
      expect(container.querySelector(".floatbar__pill--crit")).not.toBeNull();
    });
  });

  it("keeps a selected non-balance metric's percentage for a balance-only provider", async () => {
    const base = snapshot("deepseek", "DeepSeek", 0, { resetDescription: "¥231.01" });
    tauriMocks.getCachedProviders.mockResolvedValue([
      {
        ...base,
        balanceText: "¥231.01",
        selectedMetric: { ...base.primary, usedPercent: 40, windowMinutes: 1440, resetDescription: null },
      },
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ enabledProviders: ["deepseek"] }));
    const { container } = renderFloatBar(bootstrap({ enabledProviders: ["deepseek"] }));
    await waitFor(() => {
      const pct = container.querySelector(".floatbar__pct")?.textContent ?? "";
      expect(pct).toContain("%");
      expect(pct).not.toContain("¥231.01");
    });
  });

  it("applies warning tone when remaining drops below the high threshold", async () => {
    // highUsageThreshold = 70 → high-remaining cutoff = 30%.
    // claude at 80% used → 20% remaining → critical (also below crit cutoff 10).
    // Use 75% used → 25% remaining → warn (between 10 and 30).
    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("claude", "Claude", 75)]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    const { container } = renderFloatBar(bootstrap());
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill--warn")).not.toBeNull();
    });
  });

  it("follows a provider's Custom quota warnings and drops the tone when they are Off", async () => {
    // 50% used is below the global 70% high threshold, but above a Custom 40%.
    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("claude", "Claude", 50)]);
    const customWarnings: Partial<SettingsSnapshot> = {
      providerQuotaWarnings: { claude: { session: { enabled: true, high: 40, critical: 90 } } },
    };
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings(customWarnings));
    const custom = renderFloatBar(bootstrap(customWarnings));
    await waitFor(() => {
      expect(custom.container.querySelector(".floatbar__pill--warn")).not.toBeNull();
    });
    custom.unmount();

    tauriMocks.getCachedProviders.mockResolvedValue([snapshot("claude", "Claude", 95)]);
    const offWarnings: Partial<SettingsSnapshot> = {
      providerQuotaWarnings: { claude: { session: { enabled: false } } },
    };
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings(offWarnings));
    const off = renderFloatBar(bootstrap(offWarnings));
    await waitFor(() => {
      expect(off.container.querySelector(".floatbar__pill--ok")).not.toBeNull();
    });
  });

  it("picks the quota warning window by card lane, not by window length", async () => {
    // A monthly primary lane is the Session window for cards and toasts, so
    // Session Off drops its tone even though the window is longer than a week.
    const monthly = { ...rateWindow(95), windowMinutes: 30 * 24 * 60 };
    tauriMocks.getCachedProviders.mockResolvedValue([
      { ...snapshot("claude", "Claude", 95), primary: monthly, selectedMetric: monthly },
    ]);
    const sessionOff: Partial<SettingsSnapshot> = {
      providerQuotaWarnings: { claude: { session: { enabled: false } } },
    };
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings(sessionOff));
    const off = renderFloatBar(bootstrap(sessionOff));
    await waitFor(() => {
      expect(off.container.querySelector(".floatbar__pill--ok")).not.toBeNull();
    });
    off.unmount();

    // A selected secondary lane with no window length is the Weekly window.
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 10, {
        informational: true,
        secondary: { used: 50 },
      }),
    ]);
    const weeklyCustom: Partial<SettingsSnapshot> = {
      providerQuotaWarnings: { claude: { weekly: { high: 40, critical: 90 } } },
    };
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings(weeklyCustom));
    const weekly = renderFloatBar(bootstrap(weeklyCustom));
    await waitFor(() => {
      expect(weekly.container.querySelector(".floatbar__pill--warn")).not.toBeNull();
    });
  });

  it("applies critical tone when the provider is exhausted", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 100, { exhausted: true }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    const { container } = renderFloatBar(bootstrap());
    await waitFor(() => {
      expect(container.querySelector(".floatbar__pill--crit")).not.toBeNull();
    });
  });

  it("filters to the floatBarProviderIds allowlist when non-empty", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 30),
      snapshot("codex", "Codex", 50),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarProviderIds: ["codex"] }),
    );

    const { container } = renderFloatBar(
      bootstrap({ floatBarProviderIds: ["codex"] }),
    );
    await waitFor(() => {
      const pills = container.querySelectorAll(".floatbar__pill");
      expect(pills.length).toBe(1);
      expect(pills[0].getAttribute("title")).toMatch(/Codex/);
    });
  });

  it("gives near-black brands a lifted tint for the dark floating glass only", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("typesafe", "TypeSafe", 60),
      snapshot("grok", "Grok", 40),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ enabledProviders: ["typesafe", "grok"] }),
    );

    const { container } = renderFloatBar(
      bootstrap({ enabledProviders: ["typesafe", "grok"] }),
    );
    await waitFor(() => {
      expect(container.querySelectorAll(".floatbar__pill").length).toBe(2);
    });
    const [typesafe, grok] = Array.from(
      container.querySelectorAll<HTMLElement>(".floatbar__pill"),
    );
    // TypeSafe keeps the Mac #111111 and adds the dark-surface tint.
    expect(typesafe.style.getPropertyValue("--brand")).toBe("#111111");
    expect(typesafe.style.getPropertyValue("--brand-dark")).toBe("#707070");
    const icon = typesafe.querySelector<HTMLElement>(".provider-icon")!;
    expect(icon.style.getPropertyValue("--provider-brand")).toBe("#111111");
    expect(icon.style.getPropertyValue("--provider-brand-dark")).toBe("#707070");
    // Grok's Mac green already reads on dark and gets no tint.
    expect(grok.style.getPropertyValue("--brand")).toBe("#10a37f");
    expect(grok.style.getPropertyValue("--brand-dark")).toBe("");
    expect(
      grok.querySelector<HTMLElement>(".provider-icon")!.style.getPropertyValue(
        "--provider-brand-dark",
      ),
    ).toBe("");
  });

  it("does not show stale cached providers when all providers are disabled", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 30),
      snapshot("codex", "Codex", 50),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ enabledProviders: [] }),
    );

    const { container } = renderFloatBar(bootstrap({ enabledProviders: [] }));
    await waitFor(() => {
      expect(container.querySelectorAll(".floatbar__pill").length).toBe(0);
      expect(container.querySelector(".floatbar__empty")).not.toBeNull();
    });
  });

  it("shows an empty state when no providers match", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    const { container } = renderFloatBar(bootstrap());
    await waitFor(() => {
      expect(container.querySelector(".floatbar__empty")).not.toBeNull();
    });
  });

  it("applies the light-background class and CSS opacity", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarDarkText: true, floatBarOpacity: 45 }),
    );

    const { container } = renderFloatBar(
      bootstrap({ floatBarDarkText: true, floatBarOpacity: 45 }),
    );

    await waitFor(() => {
      const bar = container.querySelector<HTMLElement>(".floatbar");
      expect(bar).not.toBeNull();
      expect(bar?.classList.contains("floatbar--light-bg")).toBe(true);
      expect(bar?.style.opacity).toBe("0.45");
    });
  });

  it("applies the configured scale as a CSS variable", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ floatBarScale: 150 }));

    const { container } = renderFloatBar(bootstrap({ floatBarScale: 150 }));

    await waitFor(() => {
      const bar = container.querySelector<HTMLElement>(".floatbar");
      expect(bar).not.toBeNull();
      expect(bar?.style.getPropertyValue("--floatbar-scale")).toBe("1.5");
    });
  });

  it("resizes the native window in physical pixels at the WebView DPI", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());
    const originalDevicePixelRatio = window.devicePixelRatio;
    Object.defineProperty(window, "devicePixelRatio", {
      configurable: true,
      value: 1.5,
    });
    const rectSpy = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockReturnValue({
        x: 0,
        y: 0,
        width: 100,
        height: 20,
        top: 0,
        right: 100,
        bottom: 20,
        left: 0,
        toJSON: () => ({}),
      });

    try {
      renderFloatBar(bootstrap());

      await waitFor(() => {
        expect(coreMocks.invoke).toHaveBeenCalledWith("resize_float_bar", {
          width: 162,
          height: 42,
        });
      });
    } finally {
      rectSpy.mockRestore();
      Object.defineProperty(window, "devicePixelRatio", {
        configurable: true,
        value: originalDevicePixelRatio,
      });
    }
  });

  it("uses the localized reset formatter in pill tooltips", async () => {
    const resetsAt = new Date(Date.now() + 3 * 60 * 60_000 + 42 * 60_000).toISOString();
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 20, { resetsAt }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    const { container } = renderFloatBar(bootstrap());

    await waitFor(() => {
      const title = container
        .querySelector(".floatbar__pill")
        ?.getAttribute("title");
      expect(title).toContain("Claude: 20% used");
      expect(title).toMatch(/Resets in 3h 4[12]m/);
      expect(title).not.toContain("Resets in due now");
    });
  });

  it("names a normal pill for screen readers with its provider, value and reset", async () => {
    const resetsAt = new Date(Date.now() + 3 * 60 * 60_000 + 42 * 60_000).toISOString();
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 20, { resetsAt }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());

    renderFloatBar(bootstrap());

    await waitFor(() => {
      expect(
        screen.getByRole("group", { name: /^Claude, 20% used, Resets in 3h 4[12]m$/ }),
      ).toHaveClass("floatbar__pill");
    });
  });

  it("keeps the problem label in the accessible name of a problem pill", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("gemini", "Gemini", 12, { error: "boom", errorState: "unknown" }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(settings({ enabledProviders: ["gemini"] }));

    renderFloatBar(bootstrap({ enabledProviders: ["gemini"] }));

    await waitFor(() => {
      expect(
        screen.getByRole("group", { name: "Gemini, Usage unavailable" }),
      ).toHaveClass("floatbar__pill--crit");
    });
  });

  it("can render a next reset icon and time in provider pills", async () => {
    const resetsAt = new Date(Date.now() + 2 * 60 * 60_000 + 5 * 60_000).toISOString();
    tauriMocks.getCachedProviders.mockResolvedValue([
      snapshot("claude", "Claude", 20, { resetsAt }),
    ]);
    tauriMocks.getSettingsSnapshot.mockResolvedValue(
      settings({ floatBarShowResetInline: true }),
    );

    const { container } = renderFloatBar(
      bootstrap({ floatBarShowResetInline: true }),
    );

    await waitFor(() => {
      const reset = container.querySelector(".floatbar__reset");
      expect(reset).not.toBeNull();
      expect(reset?.getAttribute("aria-label")).toMatch(/Resets in 2h [45]m/);
      expect(reset?.textContent).toMatch(/2h [45]m/);
      expect(reset?.textContent).not.toContain("Resets in");
    });
  });

  it("compacts localized reset text from the timestamp", async () => {
    const now = Date.parse("2024-06-01T00:00:00Z");
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(now);
    try {
      const fullResetText = "4 小时 59 分钟后重置";
      tauriMocks.getLocaleStrings.mockResolvedValue(
        buildBundle(
          {
            ResetsInHoursMinutes: "{} 小时 {} 分钟后重置",
            TrayResetsDueNow: "现在重置",
          },
          "chinese",
        ),
      );
      tauriMocks.getCachedProviders.mockResolvedValue([
        snapshot("claude", "Claude", 20, {
          resetsAt: "2024-06-01T04:59:00Z",
        }),
      ]);
      tauriMocks.getSettingsSnapshot.mockResolvedValue(
        settings({ floatBarShowResetInline: true }),
      );

      const { container } = renderFloatBar(
        bootstrap({ floatBarShowResetInline: true }),
      );

      await waitFor(() => {
        const reset = container.querySelector(".floatbar__reset");
        expect(reset?.querySelector(".floatbar__reset-time")).toHaveTextContent(
          "4h 59m",
        );
        expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toContain(
          fullResetText,
        );
        expect(reset?.getAttribute("title")).toBe(fullResetText);
        expect(reset?.getAttribute("aria-label")).toBe(fullResetText);
      });
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("compacts localized due-now reset text to now", async () => {
    const now = Date.parse("2024-06-01T00:00:00Z");
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(now);
    try {
      const fullResetText = "重置时间已到";
      tauriMocks.getLocaleStrings.mockResolvedValue(
        buildBundle(
          {
            TrayResetsDueNow: fullResetText,
          },
          "chinese",
        ),
      );
      tauriMocks.getCachedProviders.mockResolvedValue([
        snapshot("claude", "Claude", 20, {
          resetsAt: "2024-05-31T23:59:00Z",
        }),
      ]);
      tauriMocks.getSettingsSnapshot.mockResolvedValue(
        settings({ floatBarShowResetInline: true }),
      );

      const { container } = renderFloatBar(
        bootstrap({ floatBarShowResetInline: true }),
      );

      await waitFor(() => {
        const reset = container.querySelector(".floatbar__reset");
        expect(reset?.querySelector(".floatbar__reset-time")).toHaveTextContent(
          "now",
        );
        expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toContain(
          fullResetText,
        );
        expect(reset?.getAttribute("title")).toBe(fullResetText);
        expect(reset?.getAttribute("aria-label")).toBe(fullResetText);
      });
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("keeps a future sub-minute reset out of the now state", async () => {
    const now = Date.parse("2024-06-01T00:00:00Z");
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(now);
    try {
      tauriMocks.getLocaleStrings.mockResolvedValue(buildBundle({}, "chinese"));
      tauriMocks.getCachedProviders.mockResolvedValue([
        snapshot("claude", "Claude", 20, {
          resetsAt: "2024-06-01T00:00:30Z",
        }),
      ]);
      tauriMocks.getSettingsSnapshot.mockResolvedValue(
        settings({ floatBarShowResetInline: true }),
      );

      const { container } = renderFloatBar(
        bootstrap({ floatBarShowResetInline: true }),
      );

      await waitFor(() => {
        expect(container.querySelector(".floatbar__reset-time")).toHaveTextContent(
          "1m",
        );
      });
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("compacts localized day and hour reset text", async () => {
    const now = Date.parse("2024-06-01T00:00:00Z");
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(now);
    try {
      const fullResetText = "1 天 2 小时后重置";
      tauriMocks.getLocaleStrings.mockResolvedValue(
        buildBundle(
          {
            ResetsInDaysHours: "{} 天 {} 小时后重置",
          },
          "chinese",
        ),
      );
      tauriMocks.getCachedProviders.mockResolvedValue([
        snapshot("claude", "Claude", 20, {
          resetsAt: "2024-06-02T02:07:00Z",
        }),
      ]);
      tauriMocks.getSettingsSnapshot.mockResolvedValue(
        settings({ floatBarShowResetInline: true }),
      );

      const { container } = renderFloatBar(
        bootstrap({ floatBarShowResetInline: true }),
      );

      await waitFor(() => {
        const reset = container.querySelector(".floatbar__reset");
        expect(reset?.querySelector(".floatbar__reset-time")).toHaveTextContent(
          "1d 2h",
        );
        expect(container.querySelector(".floatbar__pill")?.getAttribute("title")).toContain(
          fullResetText,
        );
        expect(reset?.getAttribute("title")).toBe(fullResetText);
        expect(reset?.getAttribute("aria-label")).toBe(fullResetText);
      });
    } finally {
      nowSpy.mockRestore();
    }
  });

  it("polls refreshProvidersIfStale on the configured interval", async () => {
    vi.useFakeTimers();
    try {
      tauriMocks.getCachedProviders.mockResolvedValue([]);
      tauriMocks.getSettingsSnapshot.mockResolvedValue(settings());
      // 60s minimum is enforced in FloatBar.tsx; use the floor here.
      await act(async () => {
        renderFloatBar(bootstrap({ refreshIntervalSecs: 60 }));
      });

      // Initial tick fires synchronously on mount; useProviders is passive here
      // so the floatbar does not double-request stale refreshes at startup.
      await vi.waitFor(() => {
        expect(tauriMocks.refreshProvidersIfStale).toHaveBeenCalledTimes(1);
      });
      const initialCalls = tauriMocks.refreshProvidersIfStale.mock.calls.length;

      // Advance the timer past the 60-second interval — the floatbar tick
      // should fire again.
      await vi.advanceTimersByTimeAsync(60_000);
      expect(tauriMocks.refreshProvidersIfStale.mock.calls.length).toBeGreaterThan(
        initialCalls,
      );
    } finally {
      vi.useRealTimers();
    }
  });
});
