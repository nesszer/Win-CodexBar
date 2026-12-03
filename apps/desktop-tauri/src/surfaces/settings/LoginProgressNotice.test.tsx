import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { LocaleKey } from "../../i18n/keys";
import { LoginProgressNotice } from "./LoginProgressNotice";

const EN: Partial<Record<LocaleKey, string>> = {
  LoginPhaseWaitingBrowser: "Waiting in browser…",
  CopilotDeviceCodeCopied: "Device code copied to clipboard: {}",
  CopilotDeviceCodeVerifyAt: "Verify at: {}",
  CopilotDeviceCodeWaiting: "Complete sign in in your browser.",
  CopilotCopyCode: "Copy code",
};
const t = (key: LocaleKey) => EN[key] ?? key;

describe("LoginProgressNotice", () => {
  it("fills the upstream device-code strings in place", () => {
    render(
      <LoginProgressNotice
        progress={{
          phase: "waiting-browser",
          authLink: "https://github.com/login/device",
          userCode: "FIXT-0003",
        }}
        t={t}
        textClassName="hint"
        buttonClassName="btn"
      />,
    );
    expect(screen.getByRole("status").textContent).toBe("Waiting in browser…");
    expect(screen.getByText("FIXT-0003", { selector: "strong" }).parentElement?.textContent).toBe(
      "Device code copied to clipboard: FIXT-0003",
    );
    expect(screen.getByText("Verify at: https://github.com/login/device")).toBeTruthy();
    expect(screen.getByText("Complete sign in in your browser.")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy code" })).toHaveClass("btn");
  });

  it("shows only the status line without a code", () => {
    render(
      <LoginProgressNotice
        progress={{ phase: "requesting", authLink: null, userCode: null }}
        t={t}
        textClassName="hint"
        buttonClassName="btn"
      />,
    );
    expect(screen.getByRole("status").textContent).toBe("LoginPhaseRequesting");
    expect(screen.queryByRole("button")).toBeNull();
  });
});
