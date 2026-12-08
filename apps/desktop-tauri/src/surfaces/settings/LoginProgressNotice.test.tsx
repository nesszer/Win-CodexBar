import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LocaleKey } from "../../i18n/keys";
import type { LoginPhasePayload } from "../../types/generated/LoginPhasePayload";

const eventMocks = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  listen: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => eventMocks);

import { useLoginPhase } from "../../hooks/useLoginPhase";
import { LoginProgressNotice } from "./LoginProgressNotice";

const EN: Partial<Record<LocaleKey, string>> = {
  LoginPhaseRequesting: "Requesting login…",
  LoginPhaseWaitingBrowser: "Waiting in browser…",
  CopilotDeviceCode: "Device code: {}",
  CopilotDeviceCodeCopied: "Device code copied to clipboard: {}",
  CopilotDeviceCodeVerifyAt: "Verify at: {}",
  CopilotDeviceCodeWaiting: "Complete sign in in your browser.",
  CopilotCopyCode: "Copy code",
  PanelCopied: "Copied",
};
const t = (key: LocaleKey) => EN[key] ?? key;

/** The hook and the notice wired as the Settings panels wire them. */
function Harness() {
  const { progress, markCodeCopied } = useLoginPhase("copilot");
  if (!progress) return null;
  return (
    <LoginProgressNotice
      progress={progress}
      t={t}
      textClassName="hint"
      buttonClassName="btn"
      onCodeCopied={markCodeCopied}
    />
  );
}

function mockClipboard(writeText: ((text: string) => Promise<void>) | undefined) {
  Object.defineProperty(navigator, "clipboard", {
    value: writeText ? { writeText } : undefined,
    configurable: true,
  });
}

async function showCode(code: string) {
  render(<Harness />);
  await waitFor(() => expect(eventMocks.listeners.has("login-phase")).toBe(true));
  const payload: LoginPhasePayload = {
    providerId: "copilot",
    phase: "waiting-browser",
    authLink: "https://github.com/login/device",
    userCode: code,
  };
  act(() => eventMocks.listeners.get("login-phase")?.({ payload }));
}

/** The text of the line holding the code. */
function codeLine(code: string) {
  return screen.getByText(code, { selector: "strong" }).parentElement?.textContent;
}

beforeEach(() => {
  eventMocks.listeners.clear();
  eventMocks.listen.mockImplementation((name: string, handler: (event: { payload: unknown }) => void) => {
    eventMocks.listeners.set(name, handler);
    return Promise.resolve(() => eventMocks.listeners.delete(name));
  });
});

describe("LoginProgressNotice", () => {
  it("says the code was copied once the automatic copy succeeds", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    mockClipboard(writeText);
    await showCode("FIXT-0003");

    await waitFor(() => expect(codeLine("FIXT-0003")).toBe("Device code copied to clipboard: FIXT-0003"));
    expect(writeText).toHaveBeenCalledWith("FIXT-0003");
    // One status region holds every line, so the code is announced too.
    const status = screen.getByRole("status");
    expect(status.textContent).toContain("Waiting in browser…");
    expect(status.textContent).toContain("FIXT-0003");
    expect(status.textContent).toContain("Verify at: https://github.com/login/device");
    expect(status.textContent).toContain("Complete sign in in your browser.");
    expect(status.querySelector("[role=status]")).toBeNull();
  });

  it("shows the code without claiming a copy when the automatic copy is rejected", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("denied"));
    mockClipboard(writeText);
    await showCode("FIXT-0006");

    await waitFor(() => expect(writeText).toHaveBeenCalled());
    await act(async () => {});
    expect(codeLine("FIXT-0006")).toBe("Device code: FIXT-0006");
  });

  it("shows the code without claiming a copy when there is no clipboard", async () => {
    mockClipboard(undefined);
    await showCode("FIXT-0007");

    expect(codeLine("FIXT-0007")).toBe("Device code: FIXT-0007");
  });

  it("keeps Copy code usable and shows no Copied when the manual copy is rejected", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("denied"));
    mockClipboard(writeText);
    await showCode("FIXT-0008");
    await act(async () => {});

    writeText.mockClear();
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    });
    expect(writeText).toHaveBeenCalledWith("FIXT-0008");
    expect(screen.queryByRole("button", { name: "Copied" })).toBeNull();
    const button = screen.getByRole("button", { name: "Copy code" });
    expect(button.hasAttribute("disabled")).toBe(false);
    expect(codeLine("FIXT-0008")).toBe("Device code: FIXT-0008");
  });

  it("shows Copied and the copied line after a manual copy succeeds", async () => {
    // The automatic copy fails, the manual one goes through.
    const writeText = vi.fn().mockRejectedValueOnce(new Error("denied")).mockResolvedValue(undefined);
    mockClipboard(writeText);
    await showCode("FIXT-0009");
    await act(async () => {});
    expect(codeLine("FIXT-0009")).toBe("Device code: FIXT-0009");

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    });
    expect(screen.getByRole("button", { name: "Copied" })).toBeTruthy();
    expect(codeLine("FIXT-0009")).toBe("Device code copied to clipboard: FIXT-0009");
  });

  it("does not carry a late Copied from the previous code to a new one", async () => {
    let resolveManual: () => void = () => {};
    const writeText = vi
      .fn()
      .mockResolvedValueOnce(undefined) // automatic copy of the first code
      .mockImplementationOnce(() => new Promise<void>((resolve) => (resolveManual = resolve))) // manual copy of it
      .mockImplementation(() => new Promise<void>(() => {})); // automatic copy of the second code stays pending
    mockClipboard(writeText);
    await showCode("FIXT-0014");
    await act(async () => {});

    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    const payload: LoginPhasePayload = {
      providerId: "copilot",
      phase: "waiting-browser",
      authLink: "https://github.com/login/device",
      userCode: "FIXT-0015",
    };
    act(() => eventMocks.listeners.get("login-phase")?.({ payload }));
    await act(async () => resolveManual());

    expect(screen.queryByRole("button", { name: "Copied" })).toBeNull();
    expect(codeLine("FIXT-0015")).toBe("Device code: FIXT-0015");
  });

  it("starts no Copied timer when the copy finishes after the button is gone", async () => {
    let resolveManual: () => void = () => {};
    const writeText = vi
      .fn()
      .mockImplementationOnce(() => new Promise<void>((resolve) => (resolveManual = resolve)));
    mockClipboard(writeText);
    render(
      <LoginProgressNotice
        progress={{ phase: "waiting-browser", authLink: null, userCode: "FIXT-0016", codeCopy: null }}
        t={t}
        textClassName="hint"
        buttonClassName="btn"
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Copy code" }));
    const setTimeoutSpy = vi.spyOn(window, "setTimeout");
    try {
      cleanup();
      await act(async () => resolveManual());
      // The 900 ms "Copied" reset would fire after the test environment is gone.
      expect(setTimeoutSpy.mock.calls.filter((call) => call[1] === 900)).toHaveLength(0);
    } finally {
      setTimeoutSpy.mockRestore();
    }
  });

  it("shows only the status line without a code", () => {
    render(
      <LoginProgressNotice
        progress={{ phase: "requesting", authLink: null, userCode: null, codeCopy: null }}
        t={t}
        textClassName="hint"
        buttonClassName="btn"
      />,
    );
    expect(screen.getByRole("status").textContent).toBe("Requesting login…");
    expect(screen.queryByRole("button")).toBeNull();
  });
});
