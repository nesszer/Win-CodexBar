import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const tauriMocks = vi.hoisted(() => ({
  getErrorReportingConfig: vi.fn(),
  updateSettings: vi.fn(),
  getLocaleStrings: vi.fn(),
  setUiLanguage: vi.fn(),
}));

vi.mock("../lib/tauri", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../lib/tauri")>()),
  ...tauriMocks,
}));
vi.mock("@tauri-apps/api/event", () => import("../test/mocks/event"));

import { LocaleProvider } from "../i18n/LocaleProvider";
import { buildBundle } from "../test/localeHarness";
import ErrorReportingPrompt from "./ErrorReportingPrompt";

const englishStrings = {
  ErrorReportingPromptTitle: "Send error reports?",
  ErrorReportingHelper: "Send crash and error reports to the CodexBar developers through Sentry.",
  ErrorReportingPromptAccept: "Send reports",
  ErrorReportingPromptDecline: "No thanks",
};

function renderPrompt(answered = false) {
  return render(
    <LocaleProvider>
      <ErrorReportingPrompt answered={answered} />
    </LocaleProvider>,
  );
}

function settingsSnapshotStub() {
  return { errorReportingEnabled: true, errorReportingPrompted: true };
}

describe("ErrorReportingPrompt", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    tauriMocks.getLocaleStrings.mockResolvedValue(buildBundle(englishStrings));
    tauriMocks.getErrorReportingConfig.mockResolvedValue({
      enabled: false,
      release: "test",
      available: true,
    });
    tauriMocks.updateSettings.mockResolvedValue(settingsSnapshotStub());
  });

  it("stays hidden and never asks the config command when already answered", async () => {
    const { container } = renderPrompt(true);

    await act(async () => {});
    expect(tauriMocks.getErrorReportingConfig).not.toHaveBeenCalled();
    expect(container.querySelector(".error-report-prompt")).toBeNull();
  });

  it("stays hidden when the build has no error reporting DSN", async () => {
    tauriMocks.getErrorReportingConfig.mockResolvedValue({
      enabled: false,
      release: "test",
      available: false,
    });
    const { container } = renderPrompt();

    await waitFor(() => expect(tauriMocks.getErrorReportingConfig).toHaveBeenCalled());
    await act(async () => {});
    expect(container.querySelector(".error-report-prompt")).toBeNull();
  });

  it("stays hidden and shows nothing when the config command rejects", async () => {
    tauriMocks.getErrorReportingConfig.mockRejectedValue(new Error("bridge down"));
    const { container } = renderPrompt();

    await waitFor(() => expect(tauriMocks.getErrorReportingConfig).toHaveBeenCalled());
    await act(async () => {});
    expect(container.querySelector(".error-report-prompt")).toBeNull();
    expect(tauriMocks.updateSettings).not.toHaveBeenCalled();
  });

  it("shows a labelled, non-blocking region with two equal buttons and no close control", async () => {
    renderPrompt();

    const region = await screen.findByRole("region", { name: "Send error reports?" });
    expect(region).toHaveTextContent(
      "Send crash and error reports to the CodexBar developers through Sentry.",
    );
    const accept = screen.getByRole("button", { name: "Send reports" });
    const decline = screen.getByRole("button", { name: "No thanks" });
    expect(accept.getAttribute("type")).toBe("button");
    expect(decline.getAttribute("type")).toBe("button");
    expect(within(region).getAllByRole("button")).toHaveLength(2);
    expect(screen.queryByRole("button", { name: /close|dismiss/i })).toBeNull();
    expect(tauriMocks.updateSettings).not.toHaveBeenCalled();
  });

  it("sends only the enable patch when Send reports is pressed, then hides", async () => {
    renderPrompt();

    fireEvent.click(await screen.findByRole("button", { name: "Send reports" }));

    await waitFor(() => expect(screen.queryByRole("region")).toBeNull());
    expect(tauriMocks.updateSettings).toHaveBeenCalledTimes(1);
    expect(tauriMocks.updateSettings).toHaveBeenCalledWith({ errorReportingEnabled: true });
  });

  it("sends only the disable patch when No thanks is pressed, then hides", async () => {
    renderPrompt();

    fireEvent.click(await screen.findByRole("button", { name: "No thanks" }));

    await waitFor(() => expect(screen.queryByRole("region")).toBeNull());
    expect(tauriMocks.updateSettings).toHaveBeenCalledTimes(1);
    expect(tauriMocks.updateSettings).toHaveBeenCalledWith({ errorReportingEnabled: false });
  });

  it("disables both buttons while the answer is saving", async () => {
    let finishSave: (value: unknown) => void = () => {};
    tauriMocks.updateSettings.mockReturnValue(
      new Promise((resolve) => {
        finishSave = resolve;
      }),
    );
    renderPrompt();

    fireEvent.click(await screen.findByRole("button", { name: "Send reports" }));

    expect(screen.getByRole("button", { name: "Send reports" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "No thanks" })).toBeDisabled();
    await act(async () => finishSave(settingsSnapshotStub()));
  });

  it("keeps the card and re-enables both buttons when saving fails", async () => {
    tauriMocks.updateSettings.mockRejectedValue(new Error("save failed"));
    renderPrompt();

    fireEvent.click(await screen.findByRole("button", { name: "No thanks" }));

    await waitFor(() =>
      expect(screen.getByRole("button", { name: "No thanks" })).toBeEnabled(),
    );
    expect(screen.getByRole("region", { name: "Send error reports?" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Send reports" })).toBeEnabled();
  });
});
