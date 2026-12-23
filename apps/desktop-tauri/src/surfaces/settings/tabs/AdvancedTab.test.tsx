import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const tauriMocks = vi.hoisted(() => ({
  getSafeDiagnostics: vi.fn(),
  getHttpServerState: vi.fn(() => new Promise(() => {})),
  applyHttpServerConfig: vi.fn(),
  registerGlobalShortcut: vi.fn().mockResolvedValue(undefined),
  unregisterGlobalShortcut: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("../../../lib/tauri", () => tauriMocks);
vi.mock("../../../hooks/useLocale", () => import("../../../test/mocks/locale"));

import AdvancedTab from "./AdvancedTab";
import type { SettingsSnapshot } from "../../../types/bridge";
import { makeSettings } from "../../../test/fixtures";

const settings: SettingsSnapshot = makeSettings({
  enabledProviders: [],
  menuBarShowsHighestUsage: true,
  menuBarShowsPercent: true,
  menuBarIconStyle: "percent",
  showAsUsed: false,
  showAllTokenAccountsInMenu: true,
  menuBarDisplayMode: "compact",
  globalShortcut: "",
  claudeAvoidKeychainPrompts: true,
  floatBarOpacity: 0.9,
});

describe("AdvancedTab", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    tauriMocks.getSafeDiagnostics.mockResolvedValue("diagnostics text");
  });

  it("copies safe diagnostics to the clipboard", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.assign(navigator, { clipboard: { writeText } });

    render(<AdvancedTab settings={settings} set={vi.fn()} saving={false} />);

    screen.getByRole("heading", { name: "DiagnosticsSectionHeading" });
    fireEvent.click(
      screen.getByRole("button", { name: "DiagnosticsCopyButton" }),
    );

    await waitFor(() => {
      expect(tauriMocks.getSafeDiagnostics).toHaveBeenCalled();
    });
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("diagnostics text");
    });
    await waitFor(() => {
      expect(screen.getAllByText("DiagnosticsCopied").length).toBeGreaterThan(0);
    });
  });


  it("toggles sharing usage with the CLI", () => {
    const set = vi.fn();
    const { rerender } = render(
      <AdvancedTab settings={settings} set={set} saving={false} />,
    );

    const toggle = screen.getByRole("checkbox", { name: "ShareUsageWithCliLabel" });
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);
    expect(set).toHaveBeenCalledWith({ shareUsageWithCli: true });

    rerender(
      <AdvancedTab
        settings={{ ...settings, shareUsageWithCli: true }}
        set={set}
        saving={false}
      />,
    );
    expect(
      screen.getByRole("checkbox", { name: "ShareUsageWithCliLabel" }),
    ).toBeChecked();
  });

  it("toggles sending error reports", () => {
    const set = vi.fn();
    const { rerender } = render(
      <AdvancedTab settings={settings} set={set} saving={false} />,
    );

    const toggle = screen.getByRole("checkbox", { name: "ErrorReportingLabel" });
    expect(toggle).not.toBeChecked();
    fireEvent.click(toggle);
    expect(set).toHaveBeenCalledWith({ errorReportingEnabled: true });

    rerender(
      <AdvancedTab
        settings={{ ...settings, errorReportingEnabled: true }}
        set={set}
        saving={false}
      />,
    );
    expect(
      screen.getByRole("checkbox", { name: "ErrorReportingLabel" }),
    ).toBeChecked();
  });

  it("keeps proxy text edits local until blur or Enter", () => {
    const set = vi.fn();
    render(
      <AdvancedTab
        settings={{
          ...settings,
          httpProxyEnabled: true,
          httpProxyUrl: "http://old-proxy:8080",
          httpProxyUsername: "old-user",
        }}
        set={set}
        saving={false}
      />,
    );

    const url = screen.getByLabelText("NetworkProxyUrlLabel");
    fireEvent.change(url, { target: { value: "  http://127.0.0.1:7890  " } });
    expect(url).toHaveValue("  http://127.0.0.1:7890  ");
    expect(set).not.toHaveBeenCalled();
    fireEvent.blur(url);
    expect(set).toHaveBeenCalledWith({ httpProxyUrl: "http://127.0.0.1:7890" });

    set.mockClear();
    const user = screen.getByDisplayValue("old-user");
    fireEvent.focus(user);
    fireEvent.change(user, { target: { value: "  alice  " } });
    expect(set).not.toHaveBeenCalled();
    fireEvent.blur(user);
    expect(set).toHaveBeenCalledWith({ httpProxyUsername: "alice" });

    set.mockClear();
    const password = screen.getByLabelText("NetworkProxyPasswordLabel");
    fireEvent.change(password, { target: { value: "secret with spaces" } });
    expect(set).not.toHaveBeenCalled();
    fireEvent.blur(password);
    expect(set).toHaveBeenCalledWith({ httpProxyPassword: "secret with spaces" });
  });

  describe("write-only proxy password", () => {
    const proxy = (hasProxyPassword: boolean) =>
      makeSettings({ ...settings, httpProxyEnabled: true, hasProxyPassword });

    it("starts empty and sends nothing when blurred empty", () => {
      const set = vi.fn();
      render(<AdvancedTab settings={proxy(true)} set={set} saving={false} />);
      const password = screen.getByLabelText("NetworkProxyPasswordLabel");
      expect(password).toHaveValue("");
      fireEvent.focus(password);
      fireEvent.blur(password);
      expect(set).not.toHaveBeenCalled();
    });

    it("sends a typed password on blur and empties the field", () => {
      const set = vi.fn();
      render(<AdvancedTab settings={proxy(false)} set={set} saving={false} />);
      const password = screen.getByLabelText("NetworkProxyPasswordLabel");
      fireEvent.change(password, { target: { value: "synthetic-proxy-password" } });
      fireEvent.blur(password);
      expect(set).toHaveBeenCalledTimes(1);
      expect(set).toHaveBeenCalledWith({ httpProxyPassword: "synthetic-proxy-password" });
      expect(password).toHaveValue("");
    });

    it("shows the saved indicator and clears with an empty string", () => {
      const set = vi.fn();
      render(<AdvancedTab settings={proxy(true)} set={set} saving={false} />);
      expect(screen.getByText("NetworkProxyPasswordSaved")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "NetworkProxyPasswordClear" }));
      expect(set).toHaveBeenCalledWith({ httpProxyPassword: "" });
    });

    it("keeps Clear clickable while a save is in flight", () => {
      const set = vi.fn();
      render(<AdvancedTab settings={proxy(true)} set={set} saving={true} />);
      const clear = screen.getByRole("button", { name: "NetworkProxyPasswordClear" });
      expect(clear).toBeEnabled();
      fireEvent.click(clear);
      expect(set).toHaveBeenCalledWith({ httpProxyPassword: "" });
    });

    it("disables Clear like the field while the proxy is off", () => {
      render(
        <AdvancedTab
          settings={makeSettings({ ...settings, httpProxyEnabled: false, hasProxyPassword: true })}
          set={vi.fn()}
          saving={false}
        />,
      );
      expect(screen.getByLabelText("NetworkProxyPasswordLabel")).toBeDisabled();
      expect(screen.getByRole("button", { name: "NetworkProxyPasswordClear" })).toBeDisabled();
    });

    it("hides the indicator and Clear when no password is saved", () => {
      render(<AdvancedTab settings={proxy(false)} set={vi.fn()} saving={false} />);
      expect(screen.queryByText("NetworkProxyPasswordSaved")).toBeNull();
      expect(screen.queryByRole("button", { name: "NetworkProxyPasswordClear" })).toBeNull();
    });
  });

  it("shows an error when copying diagnostics fails", async () => {
    tauriMocks.getSafeDiagnostics.mockRejectedValue(new Error("invoke failed"));
    render(<AdvancedTab settings={settings} set={vi.fn()} saving={false} />);

    screen.getByRole("heading", { name: "DiagnosticsSectionHeading" });
    fireEvent.click(
      screen.getByRole("button", { name: "DiagnosticsCopyButton" }),
    );
    await waitFor(() => {
      expect(
        screen.getAllByText(/DiagnosticsCopyFailed/).length,
      ).toBeGreaterThan(0);
    });
  });

  it("leaves Hooks to Settings > Hooks", () => {
    render(<AdvancedTab settings={settings} set={vi.fn()} saving={false} />);
    expect(screen.queryByText("HooksEnableLabel")).toBeNull();
  });

  it("leaves Agent sessions to Settings > Menu", () => {
    render(<AdvancedTab settings={settings} set={vi.fn()} saving={false} />);
    expect(screen.queryByText("AgentSessionsTitle")).toBeNull();
    expect(screen.queryByText("AgentSessionsStayAwakeLabel")).toBeNull();
    expect(screen.queryByText("AgentSessionsSshHostsLabel")).toBeNull();
  });
});

describe("AdvancedTab Mac grouped layout", () => {
  it("orders the groups with Privacy first and no keyboard or portable preferences", () => {
    const { container } = render(
      <AdvancedTab settings={settings} set={vi.fn()} saving={false} />,
    );
    const titles = Array.from(
      container.querySelectorAll(".settings-group__title"),
      (node) => node.textContent,
    );
    expect(titles).toEqual([
      "PrivacyTitle",
      "CodexLocalLogsTitle",
      "SectionLocalIntegrations",
      "NetworkProxyTitle",
      "DiagnosticsSectionHeading",
    ]);
    expect(screen.queryByText("SectionKeyboard")).toBeNull();
    expect(screen.queryByText("SectionPreferencesTransfer")).toBeNull();
    expect(screen.queryByText("KEYCHAIN ACCESS")).toBeNull();
  });

  it("shows the credential-access footer while Credential Manager access is off", () => {
    const set = vi.fn();
    const { rerender } = render(
      <AdvancedTab settings={settings} set={set} saving={false} />,
    );
    // The Claude keychain-prompt option lives in Providers > Claude > Options (Mac parity).
    expect(screen.queryByRole("checkbox", { name: "AvoidKeychainPromptsLabel" })).toBeNull();
    expect(screen.queryByText("CredentialAccessFooter")).toBeNull();

    fireEvent.click(screen.getByRole("checkbox", { name: "DisableAllKeychainLabel" }));
    expect(set).toHaveBeenCalledWith({ disableKeychainAccess: true });

    rerender(
      <AdvancedTab
        settings={{ ...settings, disableKeychainAccess: true }}
        set={set}
        saving={false}
      />,
    );
    expect(screen.getByText("CredentialAccessFooter")).toBeInTheDocument();
  });
});
