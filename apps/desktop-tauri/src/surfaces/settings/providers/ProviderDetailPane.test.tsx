import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ProviderDetail, SettingsSnapshot, WindowPaceDetail } from "../../../types/bridge";

const tauri = vi.hoisted(() => ({
  getCredentialStorageStatus: vi.fn(),
  getProviderCookieSourceOptions: vi.fn(),
  getProviderDetail: vi.fn(),
  getProviderGatewayUrl: vi.fn(),
  getProviderRegionOptions: vi.fn(),
  getTokenAccountProviders: vi.fn(),
  openProviderDashboard: vi.fn(),
  openProviderStatusPage: vi.fn(),
  refreshProviders: vi.fn(),
  revokeProviderCredentials: vi.fn(),
  setProviderGatewayUrl: vi.fn(),
  triggerProviderLogin: vi.fn(),
  setProviderAutoResumeAfterQuotaReset: vi.fn(),
  setProviderOptionalDetails: vi.fn(),
}));
vi.mock("../../../lib/tauri", () => tauri);
const eventListeners = vi.hoisted(
  () => new Map<string, (event: { payload: unknown }) => void>(),
);
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (event: { payload: unknown }) => void) => {
    eventListeners.set(name, handler);
    return Promise.resolve(() => {});
  }),
}));
vi.mock("../../../hooks/useLocale", () => ({
  useLocale: () => ({ t: (key: string) => key, language: "english" }),
}));

// Sections that load their own data through the bridge are stubbed; the test
// covers where the pane places them, not what they load.
const { stub } = vi.hoisted(() => ({
  stub: (name: string) => () => <div data-testid={name} />,
}));
vi.mock("./sections/charts/ChartsSection", () => ({ ChartsSection: stub("charts") }));
vi.mock("./sections/UsageDetailsSection", () => ({
  // Shows the budget it was handed, so a test can see whether a reload reached it.
  UsageDetailsSection: ({ paces }: { paces: WindowPaceDetail[] }) => (
    <div data-testid="usage-details" data-budget={paces[0]?.budget?.now ?? ""} />
  ),
}));
vi.mock("./sections/UsageSourceSection", () => ({ UsageSourceSection: stub("usage-source") }));
vi.mock("./sections/CookieSourceSection", () => ({ CookieSourceSection: () => null }));
vi.mock("./sections/RegionSection", () => ({ RegionSection: () => null }));
// The last credentials callback the pane handed out, so a test can fire one
// that belongs to a provider that is no longer selected.
const credentialCallbacks = vi.hoisted(() => ({ last: undefined as (() => void) | undefined }));
vi.mock("./sections/CredentialsDispatcher", () => ({
  CredentialsDispatcher: ({ onCredentialsChanged }: { onCredentialsChanged?: () => void }) => {
    credentialCallbacks.last = onCredentialsChanged;
    return (
      <button type="button" onClick={onCredentialsChanged}>
        stub-token-saved
      </button>
    );
  },
}));
vi.mock("./ApiKeySection", () => ({ ApiKeySection: stub("api-key") }));
vi.mock("./CookieSection", () => ({ CookieSection: () => null }));
vi.mock("../tokens/TokenAccountsPanel", () => ({ TokenAccountsPanel: () => null }));
vi.mock("./sections/credentials/CodexAccountsSection", () => ({
  CodexAccountsSection: stub("codex-accounts"),
}));
vi.mock("./sections/credentials/GrokAccountsSection", () => ({ GrokAccountsSection: () => null }));
vi.mock("./sections/credentials/ClaudeAccountsSection", () => ({
  ClaudeAccountsSection: ({
    claudeSwapEnabled,
    claudeSwapExecutablePath,
  }: {
    claudeSwapEnabled?: boolean;
    claudeSwapExecutablePath?: string;
  }) => (
    <div
      data-testid="claude-accounts"
      data-swap={String(claudeSwapEnabled)}
      data-path={claudeSwapExecutablePath}
    />
  ),
}));

import { ProviderDetailPane } from "./ProviderDetailPane";

function rateWindow(usedPercent: number) {
  return {
    usedPercent,
    remainingPercent: 100 - usedPercent,
    windowMinutes: 300,
    resetsAt: null,
    resetDescription: null,
    isExhausted: false,
    reservePercent: null,
    reserveDescription: null,
    isInformational: false,
    descriptionIsDetail: false,
    reserveWillLastToReset: false,
    reserveEtaSeconds: null,
    pace: null,
    monthlyLimitBlock: null,
  };
}

function detail(id: string, extra: Partial<ProviderDetail> = {}): ProviderDetail {
  return {
    id,
    displayName: id === "codex" ? "Codex" : "Claude",
    enabled: true,
    autoResumeAfterQuotaReset: false,
    autoResumeSupported: false,
    optionalDetailsSupported: false,
    optionalDetailsEnabled: false,
    email: null,
    plan: "Pro",
    authType: null,
    sourceLabel: "oauth",
    organization: null,
    lastUpdated: null,
    session: rateWindow(30),
    weekly: rateWindow(50),
    modelSpecific: null,
    tertiary: null,
    primaryLabel: null,
    secondaryLabel: null,
    tertiaryLabelKey: null,
    monthlyPlanWindowId: null,
    tokensPerMinuteMetric: false,
    namedExtraMetrics: [],
    primaryMetricLabel: null,
    extraRateWindows: [],
    usageItems: [],
    hiddenUsageItemIds: [],
    inventory: [],
    displayDetails: [],
    subscription: null,
    cost: null,
    pace: null,
    lastError: null,
    errorState: null,
    dashboardUrl: "https://example.invalid/usage",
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
    ...extra,
  };
}

const baseSettings = {
  enabledProviders: ["codex", "claude"],
  resetTimeRelative: true,
  showAsUsed: false,
  providerMetrics: {},
  providerAccentColors: {},
  copilotSeatCreditEntitlement: null,
  hidePersonalInfo: false,
  highUsageThreshold: 80,
  criticalUsageThreshold: 95,
  providerQuotaWarnings: {},
  showNotifications: true,
  quotaWarningMarkersVisible: true,
  claudeAvoidKeychainPrompts: false,
  claudeAllowReadingClaudeCodeCredentials: false,
  claudeSwapEnabled: false,
  claudeSwapExecutablePath: "",
  disableKeychainAccess: false,
} as unknown as SettingsSnapshot;

const catalog = [{ id: "codex" }, { id: "claude" }, { id: "gemini" }];

function paceEntry(now: number): WindowPaceDetail {
  return {
    windowId: "primary",
    budget: { now, nextHour: now + 1, nextFiveHours: now + 40, today: now + 5 },
    chart: null,
  };
}

// Mounts without waiting for the first load, so fake timers can drive it.
function mountPane(providerId: string) {
  return render(
    <ProviderDetailPane
      providerId={providerId}
      settings={baseSettings}
      catalog={catalog}
      resetTimeRelative
      providerMetrics={baseSettings.providerMetrics}
      copilotSeatCreditEntitlement={baseSettings.copilotSeatCreditEntitlement}
      providerAccentColors={baseSettings.providerAccentColors}
      wayfinderGatewayUrl="http://127.0.0.1:8088"
      hidePersonalInfo={false}
      settingsDisabled={false}
      onSettingsChange={vi.fn()}
    />,
  );
}

async function renderPane(
  providerId: string,
  settings: SettingsSnapshot = baseSettings,
  onSettingsChange = vi.fn(),
) {
  const view = render(
    <ProviderDetailPane
      providerId={providerId}
      settings={settings}
      catalog={catalog}
      resetTimeRelative
      providerMetrics={settings.providerMetrics}
      copilotSeatCreditEntitlement={settings.copilotSeatCreditEntitlement}
      providerAccentColors={settings.providerAccentColors}
      wayfinderGatewayUrl="http://127.0.0.1:8088"
      hidePersonalInfo={false}
      settingsDisabled={false}
      onSettingsChange={onSettingsChange}
    />,
  );
  await screen.findByText(providerId === "codex" ? "Codex" : "Claude");
  return { ...view, onSettingsChange };
}

describe("ProviderDetailPane", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    tauri.getProviderCookieSourceOptions.mockResolvedValue([]);
    tauri.getProviderRegionOptions.mockResolvedValue([]);
    tauri.getCredentialStorageStatus.mockResolvedValue(null);
    tauri.getTokenAccountProviders.mockResolvedValue([]);
    tauri.refreshProviders.mockResolvedValue(undefined);
  });

  it.each([false, true])(
    "offers the manual User-Agent field from the provider capability (%s)",
    async (accepts) => {
      tauri.getProviderDetail.mockResolvedValue(
        detail("codex", { cookieSource: "manual", acceptsManualUserAgent: accepts }),
      );
      await renderPane("codex");
      const field = screen.queryByRole("textbox", { name: "WorkBuddyUserAgentLabel" });
      expect(field !== null).toBe(accepts);
    },
  );

  it.each<[string, Partial<ProviderDetail>, boolean]>([
    ["hides session pace when the fetch is not authoritative", { paceAuthoritative: false }, false],
    ["shows session pace when the paceAuthoritative field is absent", {}, true],
  ])("%s", async (_label, extra, shown) => {
    tauri.getProviderDetail.mockResolvedValue(
      detail("codex", {
        session: {
          ...rateWindow(40),
          pace: {
            stage: "behind",
            deltaPercent: -10,
            expectedUsedPercent: 40,
            actualUsedPercent: 30,
            etaSeconds: null,
            willLastToReset: false,
          },
        },
        ...extra,
      }),
    );
    await renderPane("codex");
    expect(screen.queryByText("PaceInReserve") !== null).toBe(shown);
  });

  it("leaves out the error group when the last fetch recorded no error", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex", { errorState: "ready" }));
    const { container } = await renderPane("codex");
    expect(container.querySelector(".provider-detail-error-group")).toBeNull();
  });

  it("drives the enabled-providers list from the header switch", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    const { onSettingsChange } = await renderPane("codex");
    const toggle = screen.getByRole("checkbox", { name: "ProviderEnabled" });
    expect(toggle).toBeChecked();
    await act(async () => fireEvent.click(toggle));
    expect(onSettingsChange).toHaveBeenCalledWith({ enabledProviders: ["claude"] });
  });

  it("shows the header switch off for a disabled provider and turns it on in catalog order", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    const settings = { ...baseSettings, enabledProviders: ["claude"] } as SettingsSnapshot;
    const { onSettingsChange } = await renderPane("codex", settings);
    const toggle = screen.getByRole("checkbox", { name: "ProviderEnabled" });
    expect(toggle).not.toBeChecked();
    await act(async () => fireEvent.click(toggle));
    expect(onSettingsChange).toHaveBeenCalledWith({ enabledProviders: ["codex", "claude"] });
  });

  it("shows sign-in progress under Switch account and clears it when the login fails", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    let rejectLogin: (reason: Error) => void = () => {};
    tauri.triggerProviderLogin.mockImplementation(
      () => new Promise<void>((_, reject) => (rejectLogin = reject)),
    );
    await renderPane("codex");
    await waitFor(() => expect(eventListeners.has("login-phase")).toBe(true));

    await act(async () => fireEvent.click(screen.getByRole("button", { name: "ActionSwitchAccount" })));
    act(() => {
      eventListeners.get("login-phase")?.({
        payload: { providerId: "codex", phase: "waiting-browser", authLink: null },
      });
    });
    expect(screen.getByText("LoginPhaseWaitingBrowser")).toHaveAttribute("role", "status");

    await act(async () => rejectLogin(new Error("fixture login failure")));
    expect(screen.queryByText("LoginPhaseWaitingBrowser")).toBeNull();
  });

  it.each([
    ["antigravity", "auto", true],
    ["antigravity", "cli", false],
    ["claude", "auto", false],
  ] as const)(
    "shows the Antigravity Google sign-in row for %s with usage source %s: %s",
    async (id, usageSource, shown) => {
      tauri.getProviderDetail.mockResolvedValue(detail(id, { usageSource, opensCliLogin: shown }));
      const settings = {
        ...baseSettings,
        antigravityAdditionalProfileHomes: [],
      } as unknown as SettingsSnapshot;
      const { unmount } = await renderPane(id, settings);
      if (shown) {
        expect(screen.getByRole("button", { name: "ActionLoginWithGoogle" })).toBeInTheDocument();
        expect(screen.getByText("AntigravityLoginHint")).toHaveClass("provider-detail-helper");
      } else {
        expect(screen.queryByRole("button", { name: "ActionLoginWithGoogle" })).toBeNull();
        expect(screen.queryByText("AntigravityLoginHint")).toBeNull();
      }
      unmount();
    },
  );

  it("shows the claude-swap path field under its Options toggle only while claude-swap is on", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("claude"));
    const { unmount } = await renderPane("claude");
    expect(screen.queryByRole("textbox", { name: "ClaudeSwapExecutablePath" })).toBeNull();
    expect(screen.getByTestId("claude-accounts")).toHaveAttribute("data-swap", "false");
    unmount();

    const on = {
      ...baseSettings,
      claudeSwapEnabled: true,
      claudeSwapExecutablePath: "C:/tools/cswap.exe",
    } as SettingsSnapshot;
    const view = await renderPane("claude", on);
    const fields = view.container.querySelector(".provider-fields-group") as HTMLElement;
    expect(within(fields).queryByRole("textbox", { name: "ClaudeSwapExecutablePath" })).toBeNull();
    const options = view.container.querySelector(".provider-options-group") as HTMLElement;
    const input = within(options).getByRole("textbox", { name: "ClaudeSwapExecutablePath" });
    expect(input).toHaveValue("C:/tools/cswap.exe");
    const toggleRow = within(options)
      .getByRole("checkbox", { name: "ClaudeSwapEnable" })
      .closest(".settings-field")!;
    expect(toggleRow.nextElementSibling).toBe(input.closest(".settings-field"));
    expect(screen.getByTestId("claude-accounts")).toHaveAttribute("data-swap", "true");
    expect(screen.getByTestId("claude-accounts")).toHaveAttribute("data-path", "C:/tools/cswap.exe");
  });

  it("reloads the credential storage summary after a stored token changes", async () => {
    const storage = (accessTokens: string) => ({
      apiKeys: "missing",
      manualCookies: "missing",
      tokenAccounts: "missing",
      accessTokens,
    });
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    tauri.getCredentialStorageStatus.mockResolvedValue(storage("missing"));
    await renderPane("codex");
    const accessTokens = () => screen.getByText("CredentialAccessTokens").nextElementSibling;
    expect(accessTokens()).toHaveTextContent("CredentialStatusNotCreated");

    tauri.getCredentialStorageStatus.mockResolvedValue(storage("protected:windows-dpapi-user"));
    await act(async () =>
      fireEvent.click(screen.getByRole("button", { name: "stub-token-saved" })),
    );

    await waitFor(() =>
      expect(accessTokens()).toHaveTextContent("CredentialProtectedPrefix (windows-dpapi-user)"),
    );
    expect(tauri.getCredentialStorageStatus).toHaveBeenCalledTimes(2);
  });

  it("reloads the credentials after a partial revoke and still shows the failure", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    tauri.getCredentialStorageStatus.mockResolvedValue({
      apiKeys: "unreadable",
      manualCookies: "missing",
      tokenAccounts: "missing",
      accessTokens: "missing",
    });
    tauri.revokeProviderCredentials.mockRejectedValue("API key: api_keys.json could not be read");
    await renderPane("codex");
    const detailCalls = tauri.getProviderDetail.mock.calls.length;

    await act(async () =>
      fireEvent.click(screen.getByRole("button", { name: "CredentialRevokeStored" })),
    );

    await waitFor(() =>
      expect(screen.getByText(/API key: api_keys.json could not be read/)).toBeInTheDocument(),
    );
    expect(tauri.getProviderDetail.mock.calls.length).toBeGreaterThan(detailCalls);
  });

  it("keeps the revoke failure when the reload after it also fails", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    tauri.getCredentialStorageStatus.mockResolvedValue({
      apiKeys: "unreadable",
      manualCookies: "missing",
      tokenAccounts: "missing",
      accessTokens: "missing",
    });
    tauri.revokeProviderCredentials.mockRejectedValue("API key: api_keys.json could not be read");
    await renderPane("codex");
    tauri.getProviderDetail.mockRejectedValue("detail offline");

    await act(async () =>
      fireEvent.click(screen.getByRole("button", { name: "CredentialRevokeStored" })),
    );

    await waitFor(() =>
      expect(
        screen.getByText(/API key: api_keys.json could not be read detail offline/),
      ).toBeInTheDocument(),
    );
  });

  it("drops the revoke failure once a later, unrelated reload finishes", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    tauri.getCredentialStorageStatus.mockResolvedValue({
      apiKeys: "unreadable",
      manualCookies: "missing",
      tokenAccounts: "missing",
      accessTokens: "missing",
    });
    tauri.revokeProviderCredentials.mockRejectedValue("API key: api_keys.json could not be read");
    await renderPane("codex");
    await act(async () =>
      fireEvent.click(screen.getByRole("button", { name: "CredentialRevokeStored" })),
    );
    await waitFor(() =>
      expect(screen.getByText(/API key: api_keys.json could not be read/)).toBeInTheDocument(),
    );

    // A later provider refresh whose reload fails reports only its own error.
    tauri.getProviderDetail.mockRejectedValue("detail offline");
    await act(async () => {
      eventListeners.get("provider-updated")?.({ payload: { providerId: "codex" } });
    });
    await waitFor(() => expect(screen.getByText(/detail offline/)).toBeInTheDocument());
    expect(screen.queryByText(/api_keys.json could not be read/)).not.toBeInTheDocument();
  });

  it("keeps a revoke failure when a reload for a provider no longer selected starts", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    tauri.getCredentialStorageStatus.mockResolvedValue({
      apiKeys: "unreadable",
      manualCookies: "missing",
      tokenAccounts: "missing",
      accessTokens: "missing",
    });
    const view = await renderPane("codex");
    const codexReload = credentialCallbacks.last;
    expect(codexReload).toBeDefined();

    tauri.getProviderDetail.mockResolvedValue(detail("claude"));
    view.rerender(
      <ProviderDetailPane
        providerId="claude"
        settings={baseSettings}
        catalog={catalog}
        resetTimeRelative
        providerMetrics={baseSettings.providerMetrics}
        copilotSeatCreditEntitlement={baseSettings.copilotSeatCreditEntitlement}
        providerAccentColors={baseSettings.providerAccentColors}
        wayfinderGatewayUrl="http://127.0.0.1:8088"
        hidePersonalInfo={false}
        settingsDisabled={false}
        onSettingsChange={view.onSettingsChange}
      />,
    );
    await screen.findByText("Claude");
    tauri.revokeProviderCredentials.mockRejectedValue("API key: api_keys.json could not be read");
    await act(async () =>
      fireEvent.click(screen.getByRole("button", { name: "CredentialRevokeStored" })),
    );
    await waitFor(() =>
      expect(screen.getByText(/API key: api_keys.json could not be read/)).toBeInTheDocument(),
    );

    // A save that started on Codex finishes now and reloads Codex.
    await act(async () => codexReload?.());
    expect(screen.getByText(/API key: api_keys.json could not be read/)).toBeInTheDocument();
  });

  it("ignores a credential reload that finishes after another provider was selected", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("codex"));
    const view = await renderPane("codex");

    let finishOldLoad: (value: ProviderDetail) => void = () => {};
    tauri.getProviderDetail.mockReturnValueOnce(
      new Promise<ProviderDetail>((resolve) => {
        finishOldLoad = resolve;
      }),
    );
    await act(async () =>
      fireEvent.click(screen.getByRole("button", { name: "stub-token-saved" })),
    );

    tauri.getProviderDetail.mockResolvedValue(detail("claude"));
    view.rerender(
      <ProviderDetailPane
        providerId="claude"
        settings={baseSettings}
        catalog={catalog}
        resetTimeRelative
        providerMetrics={baseSettings.providerMetrics}
        copilotSeatCreditEntitlement={baseSettings.copilotSeatCreditEntitlement}
        providerAccentColors={baseSettings.providerAccentColors}
        wayfinderGatewayUrl="http://127.0.0.1:8088"
        hidePersonalInfo={false}
        settingsDisabled={false}
        onSettingsChange={view.onSettingsChange}
      />,
    );
    await screen.findByText("Claude");

    await act(async () => finishOldLoad(detail("codex")));

    expect(screen.getByText("Claude")).toBeInTheDocument();
    expect(screen.queryByText("Codex")).toBeNull();
  });

  it("re-requests the detail about once a minute and draws the new budget", async () => {
    vi.useFakeTimers();
    try {
      tauri.getProviderDetail
        .mockResolvedValueOnce(detail("codex", { windowPaces: [paceEntry(20)] }))
        .mockResolvedValue(detail("codex", { windowPaces: [paceEntry(35)] }));
      mountPane("codex");
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(screen.getByTestId("usage-details")).toHaveAttribute("data-budget", "20");

      // 45 s: three clock ticks, but a minute has not passed since the first request.
      await act(() => vi.advanceTimersByTimeAsync(45_000));
      expect(tauri.getProviderDetail).toHaveBeenCalledTimes(1);

      // 60 s: the tick reaches a minute, so the detail is asked for again.
      await act(() => vi.advanceTimersByTimeAsync(15_000));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(tauri.getProviderDetail).toHaveBeenCalledTimes(2);
      expect(tauri.getProviderDetail).toHaveBeenLastCalledWith("codex");
      expect(screen.getByTestId("usage-details")).toHaveAttribute("data-budget", "35");

      // The reload only swaps the detail: no second credential or cookie load.
      expect(tauri.getCredentialStorageStatus).toHaveBeenCalledTimes(1);
      expect(tauri.getProviderCookieSourceOptions).toHaveBeenCalledTimes(1);

      // 75 s is inside the next minute, so no request; 120 s is.
      await act(() => vi.advanceTimersByTimeAsync(15_000));
      expect(tauri.getProviderDetail).toHaveBeenCalledTimes(2);
      await act(() => vi.advanceTimersByTimeAsync(45_000));
      expect(tauri.getProviderDetail).toHaveBeenCalledTimes(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it("keeps the shown detail when a silent reload fails", async () => {
    vi.useFakeTimers();
    try {
      tauri.getProviderDetail
        .mockResolvedValueOnce(detail("codex", { windowPaces: [paceEntry(20)] }))
        .mockRejectedValue(new Error("offline"));
      mountPane("codex");
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      await act(() => vi.advanceTimersByTimeAsync(60_000));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(tauri.getProviderDetail).toHaveBeenCalledTimes(2);
      expect(screen.getByTestId("usage-details")).toHaveAttribute("data-budget", "20");
      expect(screen.queryByText(/offline/)).toBeNull();
    } finally {
      vi.useRealTimers();
    }
  });

  it("skips the silent request while the Settings window is hidden", async () => {
    vi.useFakeTimers();
    let visibility = "hidden";
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      get: () => visibility,
    });
    try {
      tauri.getProviderDetail.mockResolvedValue(detail("codex", { windowPaces: [paceEntry(20)] }));
      mountPane("codex");
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(tauri.getProviderDetail).toHaveBeenCalledTimes(1);

      // Three minutes of ticks while hidden: no request.
      await act(() => vi.advanceTimersByTimeAsync(180_000));
      expect(tauri.getProviderDetail).toHaveBeenCalledTimes(1);

      // Shown again: the next tick is past a minute, so the detail is asked for.
      visibility = "visible";
      await act(() => vi.advanceTimersByTimeAsync(15_000));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(0);
      });
      expect(tauri.getProviderDetail).toHaveBeenCalledTimes(2);
    } finally {
      Reflect.deleteProperty(document, "visibilityState");
      vi.useRealTimers();
    }
  });

  it("locks Avoid keychain prompts while Credential Manager access is disabled", async () => {
    tauri.getProviderDetail.mockResolvedValue(detail("claude"));
    const settings = { ...baseSettings, disableKeychainAccess: true } as SettingsSnapshot;
    const { container } = await renderPane("claude", settings);
    const options = container.querySelector(".provider-options-group") as HTMLElement;
    const row = within(options).getByText("ProviderClaudeAvoidKeychainPrompts").closest(".settings-field") as HTMLElement;
    expect(within(row).getByRole("checkbox")).toBeDisabled();
  });
});
