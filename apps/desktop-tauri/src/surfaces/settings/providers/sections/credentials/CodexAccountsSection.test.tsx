import { act, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  CodexAccount,
  CodexAccountsStateBridge,
  CodexAccountUsageSnapshot,
  CodexSwitchResult,
} from "../../../../../types/bridge";

const tauriMocks = vi.hoisted(() => ({
  getCodexAccountsState: vi.fn(),
  codexAccountAdd: vi.fn(),
  codexAccountFetch: vi.fn(),
  codexAccountReauthenticate: vi.fn(),
  codexAccountRemove: vi.fn(),
  codexAccountSwitch: vi.fn(),
  codexAccountRestartDesktop: vi.fn(),
}));

const eventMocks = vi.hoisted(() => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));

vi.mock("../../../../../lib/tauri", () => tauriMocks);
vi.mock("@tauri-apps/api/event", () => eventMocks);

import { loadStyles, ruleBlock } from "../../../../../test/styles";
import { CodexAccountsSection } from "./CodexAccountsSection";

const t = (key: string) => key;

function account(id: string, extra: Partial<CodexAccount> = {}): CodexAccount {
  return {
    id,
    nickname: null,
    emailHint: `user-${id}@example.com`,
    authSubject: null,
    providerAccountId: null,
    workspaceAccountId: null,
    codexHomePath: `C:/fake/${id}`,
    source: "managedByApp",
    createdAt: "2024-01-01T00:00:00Z",
    updatedAt: "2024-01-01T00:00:00Z",
    lastAuthenticatedAt: null,
    ...extra,
  };
}

function snapshot(usedPercent: number, plan = "free"): CodexAccountUsageSnapshot {
  return {
    email: "user@example.com",
    providerAccountId: null,
    plan,
    allowed: true,
    limitReached: false,
    primaryWindow: { usedPercent, resetAt: null, limitWindowSeconds: 3600 },
    secondaryWindow: null,
    credits: null,
    updatedAt: "2024-01-01T00:00:00Z",
  };
}

describe("CodexAccountsSection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders nothing before the store loads, then lists accounts", async () => {
    tauriMocks.getCodexAccountsState.mockResolvedValue(
      {
        accounts: [account("1"), account("2", { source: "ambient" })],
        displayNames: {},
        accountOrdinals: { "1": 1, "2": 2 },
        snapshots: {},
        needsAuthentication: {},
      } as CodexAccountsStateBridge,
    );
    const { container } = render(<CodexAccountsSection t={t} />);
    expect(container.querySelector(".codex-accounts")).toBeNull();

    await waitFor(() => {
      expect(screen.getByText("user-1@example.com")).toBeDefined();
    });
    expect(screen.getByText("user-2@example.com")).toBeDefined();
    expect(screen.getByText("CodexAccountsSourceManaged")).toBeDefined();
    expect(screen.getByText("CodexAccountsSourceAmbient")).toBeDefined();
    expect(screen.queryByText("CodexAccountsReauthenticateButton")).toBeNull();
  });

  it("redacts every row (ambient + managed) when privacy is on", async () => {
    const ambient = account("ambient", {
      source: "ambient",
      nickname: "Private System Name",
      emailHint: "system@example.com",
    });
    const managed = account("managed", {
      nickname: "Work",
      emailHint: "work@example.com",
    });
    tauriMocks.getCodexAccountsState.mockResolvedValue({
      accounts: [ambient, managed],
      accountOrdinals: { ambient: 1, managed: 2 },
      displayNames: {
        ambient: "system@example.com — Private System Name",
        managed: "work@example.com — Work",
      },
      snapshots: {},
      needsAuthentication: {},
    } as CodexAccountsStateBridge);

    render(<CodexAccountsSection t={t} hidePersonalInfo />);
    await screen.findByText("Account 1");
    // Upstream 0.60.5 #3702 (141ecf642): every account is redacted, not only
    // ambient ones — managed accounts get the generic label too.
    expect(screen.getByText("Account 2")).toBeDefined();
    expect(
      screen.queryByText(/system@example\.com|work@example\.com|Private System Name|Work/),
    ).toBeNull();
    expect(screen.getByText("CodexAccountsSourceAmbient")).toBeDefined();
    expect(screen.getByText("CodexAccountsSourceManaged")).toBeDefined();
  });

  it("preserves both current display names when privacy is off", async () => {
    const ambient = account("ambient", {
      source: "ambient",
      nickname: "Private System Name",
      emailHint: "system@example.com",
    });
    const managed = account("managed", {
      nickname: "Work",
      emailHint: "work@example.com",
    });
    tauriMocks.getCodexAccountsState.mockResolvedValue({
      accounts: [ambient, managed],
      accountOrdinals: { ambient: 1, managed: 2 },
      displayNames: {
        ambient: "system@example.com — Private System Name",
        managed: "work@example.com — Work",
      },
      snapshots: {},
      needsAuthentication: {},
    } as CodexAccountsStateBridge);

    render(<CodexAccountsSection t={t} hidePersonalInfo={false} />);
    await screen.findByText("system@example.com — Private System Name");
    expect(screen.getByText("work@example.com — Work")).toBeDefined();
  });

  it("shows the usage pill and blocked state from a snapshot", async () => {
    tauriMocks.getCodexAccountsState.mockResolvedValue(
      {
        accounts: [account("1")],
        displayNames: {},
        accountOrdinals: { "1": 1 },
        snapshots: {
          "1": snapshot(38),
        },
        needsAuthentication: {},
      } as CodexAccountsStateBridge,
    );
    render(<CodexAccountsSection t={t} />);
    await waitFor(() => {
      expect(screen.getByText("free · 1h 62% PanelLeftSuffix")).toBeDefined();
    });
  });

  it("shows both five-hour and weekly limits in the settings pill", async () => {
    const usage = snapshot(14, "plus");
    usage.primaryWindow!.limitWindowSeconds = 18_000;
    usage.secondaryWindow = { usedPercent: 93, resetAt: null, limitWindowSeconds: 604_800 };
    tauriMocks.getCodexAccountsState.mockResolvedValue({
      accounts: [account("1")], accountOrdinals: { "1": 1 }, snapshots: { "1": usage },
    });
    render(<CodexAccountsSection t={t} />);
    expect(
      await screen.findByText("plus · 5h 86% PanelLeftSuffix · 7d 7% PanelLeftSuffix"),
    ).toBeInTheDocument();
  });

  it("shows weekly-only limits in the settings pill", async () => {
    const usage = snapshot(42, "pro");
    usage.secondaryWindow = { ...usage.primaryWindow!, limitWindowSeconds: 604_800 };
    usage.primaryWindow = null;
    tauriMocks.getCodexAccountsState.mockResolvedValue({
      accounts: [account("1")], accountOrdinals: { "1": 1 }, snapshots: { "1": usage },
    });
    render(<CodexAccountsSection t={t} />);
    expect(await screen.findByText("pro · 7d 58% PanelLeftSuffix")).toBeInTheDocument();
  });

  it("labels the settings pill as used when showAsUsed is on", async () => {
    const usage = snapshot(14, "plus");
    usage.primaryWindow!.limitWindowSeconds = 18_000;
    usage.secondaryWindow = { usedPercent: 93, resetAt: null, limitWindowSeconds: 604_800 };
    tauriMocks.getCodexAccountsState.mockResolvedValue({
      accounts: [account("1")], accountOrdinals: { "1": 1 }, snapshots: { "1": usage },
    });
    render(<CodexAccountsSection t={t} showAsUsed />);
    expect(
      await screen.findByText("plus · 5h 14% PanelUsedSuffix · 7d 93% PanelUsedSuffix"),
    ).toBeInTheDocument();
  });

  it("clamps out-of-range usage before labelling it as left", async () => {
    const usage = snapshot(130);
    tauriMocks.getCodexAccountsState.mockResolvedValue({
      accounts: [account("1")], accountOrdinals: { "1": 1 }, snapshots: { "1": usage },
    });
    render(<CodexAccountsSection t={t} />);
    expect(await screen.findByText("free · 1h 0% PanelLeftSuffix")).toBeInTheDocument();
  });

  it.each(["ambient", "managedByApp"] as const)("offers %s reauthentication and reloads the account state", async (source) => {
    const ambient = account("ambient", { source });
    tauriMocks.getCodexAccountsState
      .mockResolvedValueOnce({ accounts: [ambient], displayNames: {}, accountOrdinals: { ambient: 1 }, snapshots: {}, needsAuthentication: { ambient: true } } as CodexAccountsStateBridge)
      .mockResolvedValueOnce({ accounts: [ambient], displayNames: {}, accountOrdinals: { ambient: 1 }, snapshots: { ambient: snapshot(12) }, needsAuthentication: {} } as CodexAccountsStateBridge);
    tauriMocks.codexAccountReauthenticate.mockResolvedValue(ambient);

    render(<CodexAccountsSection t={t} />);
    await screen.findByText("CodexAccountsReauthenticateButton");

    await act(async () => {
      screen.getByText("CodexAccountsReauthenticateButton").click();
    });

    expect(tauriMocks.codexAccountReauthenticate).toHaveBeenCalledTimes(1);
    expect(tauriMocks.codexAccountReauthenticate).toHaveBeenCalledWith("ambient");
    await waitFor(() => {
      expect(screen.getByText("free · 1h 88% PanelLeftSuffix")).toBeDefined();
    });
  });

  it("does not offer a desktop session restart for a no-op switch", async () => {
    tauriMocks.getCodexAccountsState.mockResolvedValue({
      accounts: [account("1")],
      accountOrdinals: { "1": 1 },
      snapshots: {},
    });
    tauriMocks.codexAccountSwitch.mockResolvedValue({ switchId: "noop", desktopSessionRestorePath: null } as CodexSwitchResult);
    render(<CodexAccountsSection t={t} />);
    await screen.findByText("CodexAccountsSwitchButton");
    await act(async () => { screen.getByText("CodexAccountsSwitchButton").click(); });
    expect(screen.getByText("CodexSwitchSuccess")).toBeDefined();
    expect(screen.queryByText("CodexAccountsRestartDesktop")).toBeNull();
    expect(tauriMocks.codexAccountRestartDesktop).not.toHaveBeenCalled();
  });

  it("adds an account and reloads", async () => {
    tauriMocks.getCodexAccountsState.mockResolvedValueOnce(
      { accounts: [], displayNames: {}, accountOrdinals: {}, snapshots: {}, needsAuthentication: {} } as CodexAccountsStateBridge,
    );
    tauriMocks.getCodexAccountsState.mockResolvedValueOnce(
      { accounts: [account("1")], displayNames: {}, accountOrdinals: { "1": 1 }, snapshots: {}, needsAuthentication: {} } as CodexAccountsStateBridge,
    );
    render(<CodexAccountsSection t={t} />);
    await waitFor(() => {
      expect(screen.getByText("CodexAccountsAddButton")).toBeDefined();
    });

    tauriMocks.codexAccountAdd.mockResolvedValue(account("1"));
    await act(async () => {
      screen.getByText("CodexAccountsAddButton").click();
    });
    await waitFor(() => {
      expect(screen.getByText("user-1@example.com")).toBeDefined();
    });
    expect(tauriMocks.codexAccountAdd).toHaveBeenCalledTimes(1);
  });

  it.each([true, false])("offers a desktop restart even for a first switch (saved session: %s)", async (restoreExists) => {
    tauriMocks.getCodexAccountsState.mockResolvedValue(
      { accounts: [account("1")], displayNames: {}, accountOrdinals: { "1": 1 }, snapshots: {}, needsAuthentication: {} } as CodexAccountsStateBridge,
    );
    tauriMocks.codexAccountSwitch.mockResolvedValue(
      { switchId: "latest-switch", desktopSessionRestoreExists: restoreExists, desktopSessionRestorePath: "C:/s", desktopSessionBackupPath: null } as CodexSwitchResult,
    );
    render(<CodexAccountsSection t={t} />);
    await waitFor(() => {
      expect(screen.getByText("CodexAccountsSwitchButton")).toBeDefined();
    });

    await act(async () => {
      screen.getByText("CodexAccountsSwitchButton").click();
    });
    await waitFor(() => {
      expect(screen.getByText(/CodexSwitchSuccess/)).toBeDefined();
    });
    expect(screen.getByText(/CodexSwitchRestartPrompt/)).toBeDefined();

    await act(async () => {
      screen.getByText("CodexAccountsRestartDesktop").click();
    });
    expect(tauriMocks.codexAccountRestartDesktop).toHaveBeenCalledTimes(1);
    expect(tauriMocks.codexAccountRestartDesktop).toHaveBeenCalledWith("latest-switch");
    expect(screen.queryByText("CodexAccountsRestartDesktop")).toBeNull();
  });
});

// Layout containment cannot be asserted via jsdom (vitest runs with
// `css: false`, so styles.css is never applied and computed styles are
// empty). Assert the stylesheet rules directly instead: these are the exact
// properties that keep a long account email from painting over the actions
// row at the fixed 720px settings window.
const stylesSource = loadStyles();

describe("CodexAccountsSection containment styles", () => {
  it("ellipsizes the info column and pins the actions row inside the card", () => {
    const info = ruleBlock(
      stylesSource,
      ".codex-accounts-card .credential-card__info",
    );
    expect(info).toContain("min-width: 0");
    expect(info).toContain("overflow: hidden");
    expect(info).toContain("text-overflow: ellipsis");
    expect(info).toContain("white-space: nowrap");

    const title = ruleBlock(
      stylesSource,
      ".codex-accounts-card .credential-card__info strong",
    );
    expect(title).toContain("max-width: 100%");
    expect(title).toContain("overflow: hidden");
    expect(title).toContain("text-overflow: ellipsis");
    expect(title).toContain("white-space: nowrap");

    const actions = ruleBlock(
      stylesSource,
      ".codex-accounts-card .credential-card__actions",
    );
    expect(actions).toContain("flex-shrink: 0");
    expect(actions).toContain("nowrap");
  });
});
