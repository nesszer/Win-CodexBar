import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { EVENTS } from "../../../types/generated/bridgeNames";

const tauriMocks = vi.hoisted(() => ({
  cancelCookieSignIn: vi.fn(),
  getCookieSignInState: vi.fn(),
  getManualCookies: vi.fn(),
  importBrowserCookies: vi.fn(),
  listDetectedBrowsers: vi.fn(),
  removeManualCookie: vi.fn(),
  setManualCookie: vi.fn(),
  startCookieSignIn: vi.fn(),
}));

const eventMocks = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  listen: vi.fn((name: string, handler: (event: { payload: unknown }) => void) => {
    eventMocks.listeners.set(name, handler);
    return Promise.resolve(() => eventMocks.listeners.delete(name));
  }),
}));

vi.mock("../../../lib/tauri", () => tauriMocks);
vi.mock("@tauri-apps/api/event", () => ({ listen: eventMocks.listen }));
vi.mock("../../../hooks/useLocale", () => ({
  useLocale: () => ({ t: (key: string) => key }),
}));

import { CookieSection } from "./CookieSection";

function renderSection({
  providerId = "codex",
  signInSupported = false,
  onChanged,
}: {
  providerId?: string;
  signInSupported?: boolean;
  onChanged?: () => void;
} = {}) {
  return render(
    <CookieSection
      providerId={providerId}
      cookieDomain="example.com"
      signInSupported={signInSupported}
      onChanged={onChanged}
    />,
  );
}

describe("CookieSection browser detection", () => {
  beforeEach(() => {
    tauriMocks.getCookieSignInState.mockReset();
    tauriMocks.getCookieSignInState.mockResolvedValue(null);
    tauriMocks.getManualCookies.mockReset();
    tauriMocks.getManualCookies.mockResolvedValue([]);
    tauriMocks.listDetectedBrowsers.mockReset();
  });

  it("explains that no browser was found and keeps the paste box", async () => {
    tauriMocks.listDetectedBrowsers.mockResolvedValue([]);
    renderSection();

    expect(
      await screen.findByText("NoBrowsersDetectedHint"),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "BrowserCookieImportFromBrowser" }),
    ).not.toBeInTheDocument();
    expect(
      screen.getByPlaceholderText("BrowserCookiePlaceholderDefault"),
    ).toBeInTheDocument();
  });

  it("offers browser import and no empty-state hint when browsers exist", async () => {
    tauriMocks.listDetectedBrowsers.mockResolvedValue([
      { browserType: "chrome", displayName: "Google Chrome", profileCount: 1 },
    ]);
    renderSection();

    expect(
      await screen.findByRole("button", {
        name: "BrowserCookieImportFromBrowser",
      }),
    ).toBeInTheDocument();
    expect(
      screen.queryByText("NoBrowsersDetectedHint"),
    ).not.toBeInTheDocument();
  });

  it("does not claim no browsers exist when the lookup fails", async () => {
    tauriMocks.listDetectedBrowsers.mockRejectedValue(new Error("ipc down"));
    renderSection();

    await waitFor(() =>
      expect(tauriMocks.listDetectedBrowsers).toHaveBeenCalledTimes(1),
    );
    await waitFor(() =>
      expect(
        screen.getByPlaceholderText("BrowserCookiePlaceholderDefault"),
      ).toBeInTheDocument(),
    );
    expect(
      screen.queryByText("NoBrowsersDetectedHint"),
    ).not.toBeInTheDocument();
  });
});

describe("CookieSection sign-in window", () => {
  const saved = {
    providerId: "codex",
    provider: "Codex",
    savedAt: "2026-01-02 03:04",
  };

  beforeEach(() => {
    vi.resetAllMocks();
    eventMocks.listeners.clear();
    eventMocks.listen.mockImplementation(
      (name: string, handler: (event: { payload: unknown }) => void) => {
        eventMocks.listeners.set(name, handler);
        return Promise.resolve(() => eventMocks.listeners.delete(name));
      },
    );
    tauriMocks.getCookieSignInState.mockResolvedValue(null);
    tauriMocks.getManualCookies.mockResolvedValue([]);
    tauriMocks.listDetectedBrowsers.mockResolvedValue([]);
    tauriMocks.cancelCookieSignIn.mockResolvedValue(undefined);
  });

  async function clickSignIn() {
    fireEvent.click(
      await screen.findByRole("button", { name: "CookieSignInButton" }),
    );
  }

  it("is offered only for providers that support it", async () => {
    renderSection();
    await screen.findByPlaceholderText("BrowserCookiePlaceholderDefault");
    expect(
      screen.queryByRole("button", { name: "CookieSignInButton" }),
    ).not.toBeInTheDocument();
  });

  it("shows the saved cookie and refreshes the pane after signing in", async () => {
    const onChanged = vi.fn();
    tauriMocks.startCookieSignIn.mockResolvedValue("saved");
    renderSection({ signInSupported: true, onChanged });
    await screen.findByText("BrowserCookieNoneSaved");
    tauriMocks.getManualCookies.mockResolvedValue([saved]);
    await clickSignIn();

    expect(await screen.findByText("CookieSignInSaved")).toBeInTheDocument();
    expect(screen.getByText(saved.savedAt)).toBeInTheDocument();
    expect(tauriMocks.startCookieSignIn).toHaveBeenCalledWith("codex");
    expect(onChanged).toHaveBeenCalledTimes(1);
  });

  it("can be cancelled while waiting and then says nothing", async () => {
    const onChanged = vi.fn();
    let finish: (outcome: string) => void = () => {};
    tauriMocks.startCookieSignIn.mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    renderSection({ signInSupported: true, onChanged });
    await clickSignIn();

    expect(await screen.findByText("CookieSignInWaiting")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "CookieSignInCancel" }));
    expect(tauriMocks.cancelCookieSignIn).toHaveBeenCalledTimes(1);
    finish("cancelled");

    expect(
      await screen.findByRole("button", { name: "CookieSignInButton" }),
    ).toBeEnabled();
    expect(screen.queryByText("CookieSignInTimedOut")).not.toBeInTheDocument();
    expect(onChanged).not.toHaveBeenCalled();
  });

  it("keeps the cancel button after leaving and returning to settings", async () => {
    const onChanged = vi.fn();
    tauriMocks.startCookieSignIn.mockReturnValue(new Promise(() => {}));
    const first = renderSection({
      providerId: "ollama",
      signInSupported: true,
      onChanged,
    });
    await clickSignIn();
    expect(await screen.findByText("CookieSignInWaiting")).toBeInTheDocument();

    // Simulate leaving Settings (unmounting the pane while sign-in is still open).
    first.unmount();

    // Returning to Settings queries the backend and restores the waiting/cancel UI.
    tauriMocks.getCookieSignInState.mockResolvedValue("ollama");
    renderSection({ providerId: "ollama", signInSupported: true, onChanged });
    expect(await screen.findByText("CookieSignInWaiting")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "CookieSignInCancel" }));
    expect(tauriMocks.cancelCookieSignIn).toHaveBeenCalledTimes(1);

    // Backend notifies that the sign-in ended as cancelled.
    act(() => {
      eventMocks.listeners.get(EVENTS.COOKIE_SIGN_IN_CHANGED)?.({
        payload: {
          activeProviderId: null,
          finishedProviderId: "ollama",
          outcome: "cancelled",
        },
      });
    });

    expect(
      await screen.findByRole("button", { name: "CookieSignInButton" }),
    ).toBeEnabled();
    expect(onChanged).not.toHaveBeenCalled();
  });

  it("disables sign-in on another provider while a sign-in window is open", async () => {
    tauriMocks.getCookieSignInState.mockResolvedValue("ollama");
    renderSection({ providerId: "perplexity", signInSupported: true });

    const button = await screen.findByRole("button", {
      name: "CookieSignInButton",
    });
    await waitFor(() => expect(button).toBeDisabled());

    act(() => {
      eventMocks.listeners.get(EVENTS.COOKIE_SIGN_IN_CHANGED)?.({
        payload: {
          activeProviderId: null,
          finishedProviderId: "ollama",
          outcome: "cancelled",
        },
      });
    });
    await waitFor(() => expect(button).toBeEnabled());
  });

  it("explains a timeout and a failure", async () => {
    tauriMocks.startCookieSignIn.mockResolvedValueOnce("timed-out");
    tauriMocks.startCookieSignIn.mockRejectedValueOnce("WebView2 is too old");
    renderSection({ signInSupported: true });
    await clickSignIn();
    expect(await screen.findByText("CookieSignInTimedOut")).toBeInTheDocument();
    await clickSignIn();
    expect(await screen.findByText("WebView2 is too old")).toBeInTheDocument();
    expect(screen.queryByText("CookieSignInTimedOut")).not.toBeInTheDocument();
  });
});
