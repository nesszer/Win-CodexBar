import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LoginPhasePayload } from "../types/generated/LoginPhasePayload";

const eventMocks = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  listen: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => eventMocks);

import { loginPhaseLabelKey, useLoginPhase } from "./useLoginPhase";

function emit(payload: LoginPhasePayload) {
  act(() => {
    eventMocks.listeners.get("login-phase")?.({ payload });
  });
}

beforeEach(() => {
  eventMocks.listeners.clear();
  eventMocks.listen.mockImplementation(
    (name: string, handler: (event: { payload: unknown }) => void) => {
      eventMocks.listeners.set(name, handler);
      return Promise.resolve(() => eventMocks.listeners.delete(name));
    },
  );
});

async function mount(providerId: string | null) {
  const hook = renderHook(({ id }) => useLoginPhase(id), { initialProps: { id: providerId } });
  await act(async () => {});
  return hook;
}

describe("useLoginPhase", () => {
  it("tracks its own provider's phases until complete", async () => {
    const { result } = await mount("kiro");

    emit({ providerId: "kiro", phase: "requesting", authLink: null });
    expect(result.current.progress).toEqual({ phase: "requesting", authLink: null, userCode: null, codeCopy: null });

    emit({ providerId: "kiro", phase: "waiting-browser", authLink: "https://example.test/login" });
    expect(result.current.progress).toEqual({
      phase: "waiting-browser",
      authLink: "https://example.test/login",
      userCode: null,
      codeCopy: null,
    });

    emit({ providerId: "kiro", phase: "complete", authLink: null });
    expect(result.current.progress).toBeNull();
  });

  it("ignores another provider's phases", async () => {
    const { result } = await mount("kiro");

    emit({ providerId: "copilot", phase: "waiting-browser", authLink: null });
    expect(result.current.progress).toBeNull();

    emit({ providerId: "kiro", phase: "requesting", authLink: null });
    emit({ providerId: "copilot", phase: "complete", authLink: null });
    expect(result.current.progress?.phase).toBe("requesting");
  });

  it("clears on idle, on clear() and when the provider changes", async () => {
    const { result, rerender } = await mount("copilot");

    emit({ providerId: "copilot", phase: "requesting", authLink: null });
    emit({ providerId: "copilot", phase: "idle", authLink: null });
    expect(result.current.progress).toBeNull();

    emit({ providerId: "copilot", phase: "requesting", authLink: null });
    act(() => result.current.clear());
    expect(result.current.progress).toBeNull();

    emit({ providerId: "copilot", phase: "requesting", authLink: null });
    rerender({ id: "kiro" });
    await act(async () => {});
    expect(result.current.progress).toBeNull();
  });

  it("never shows the previous provider's progress, even for one render", async () => {
    const seen: string[] = [];
    const { rerender } = renderHook(
      ({ id }) => {
        const { progress } = useLoginPhase(id);
        seen.push(`${id}:${progress?.phase ?? "none"}`);
        return progress;
      },
      { initialProps: { id: "copilot" } },
    );
    await act(async () => {});
    emit({ providerId: "copilot", phase: "waiting-browser", authLink: null });
    seen.length = 0;

    rerender({ id: "kiro" });
    await act(async () => {});
    expect(seen.length).toBeGreaterThan(0);
    expect(seen.every((entry) => entry === "kiro:none")).toBe(true);

    rerender({ id: "copilot" });
    await act(async () => {});
    expect(seen[seen.length - 1]).toBe("copilot:none");
  });

  it("stops listening on unmount", async () => {
    const { unmount } = await mount("kiro");
    expect(eventMocks.listeners.has("login-phase")).toBe(true);
    unmount();
    expect(eventMocks.listeners.has("login-phase")).toBe(false);
  });

  it("keeps a device code and copies it to the clipboard once", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { result } = await mount("copilot");

    const waiting: LoginPhasePayload = {
      providerId: "copilot",
      phase: "waiting-browser",
      authLink: "https://github.com/login/device",
      userCode: "FIXT-0001",
    };
    emit(waiting);
    emit(waiting);
    expect(result.current.progress).toEqual({
      phase: "waiting-browser",
      authLink: "https://github.com/login/device",
      userCode: "FIXT-0001",
      codeCopy: "pending",
    });
    expect(writeText).toHaveBeenCalledTimes(1);
    expect(writeText).toHaveBeenCalledWith("FIXT-0001");
    await waitFor(() => expect(result.current.progress?.codeCopy).toBe("copied"));

    emit({ providerId: "copilot", phase: "complete", authLink: null });
    expect(result.current.progress).toBeNull();
  });

  it("reports a failed copy, and a later manual copy as copied", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { result } = await mount("copilot");

    emit({ providerId: "copilot", phase: "waiting-browser", authLink: null, userCode: "FIXT-0004" });
    await waitFor(() => expect(result.current.progress?.codeCopy).toBe("failed"));

    act(() => result.current.markCodeCopied("FIXT-0004"));
    expect(result.current.progress?.codeCopy).toBe("copied");
  });

  it("keeps a manual copy when the automatic write rejects afterwards", async () => {
    let rejectAuto: (error: Error) => void = () => {};
    const writeText = vi.fn(() => new Promise<void>((_, reject) => (rejectAuto = reject)));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { result } = await mount("copilot");

    emit({ providerId: "copilot", phase: "waiting-browser", authLink: null, userCode: "FIXT-0013" });
    expect(result.current.progress?.codeCopy).toBe("pending");

    act(() => result.current.markCodeCopied("FIXT-0013"));
    await act(async () => rejectAuto(new Error("denied")));
    expect(result.current.progress?.codeCopy).toBe("copied");
  });

  it("starts a new code's copy result over instead of carrying the last one", async () => {
    let resolveSecond: () => void = () => {};
    const writeText = vi
      .fn()
      .mockResolvedValueOnce(undefined)
      .mockImplementationOnce(() => new Promise<void>((resolve) => (resolveSecond = resolve)));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { result } = await mount("copilot");

    emit({ providerId: "copilot", phase: "waiting-browser", authLink: null, userCode: "FIXT-0010" });
    await waitFor(() => expect(result.current.progress?.codeCopy).toBe("copied"));

    emit({ providerId: "copilot", phase: "waiting-browser", authLink: null, userCode: "FIXT-0011" });
    expect(result.current.progress).toMatchObject({ userCode: "FIXT-0011", codeCopy: "pending" });
    expect(writeText).toHaveBeenLastCalledWith("FIXT-0011");

    await act(async () => resolveSecond());
    expect(result.current.progress).toMatchObject({ userCode: "FIXT-0011", codeCopy: "copied" });
  });

  it("drops a copy result that settles after the provider changed", async () => {
    let resolveCopy: () => void = () => {};
    const writeText = vi.fn(() => new Promise<void>((resolve) => (resolveCopy = resolve)));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { result, rerender } = await mount("copilot");

    emit({ providerId: "copilot", phase: "waiting-browser", authLink: null, userCode: "FIXT-0012" });
    rerender({ id: "kiro" });
    await act(async () => resolveCopy());
    expect(result.current.progress).toBeNull();

    rerender({ id: "copilot" });
    expect(result.current.progress).toBeNull();
  });

  it("reports a failed copy when there is no clipboard", async () => {
    Object.defineProperty(navigator, "clipboard", { value: undefined, configurable: true });
    const { result } = await mount("copilot");

    emit({ providerId: "copilot", phase: "waiting-browser", authLink: null, userCode: "FIXT-0005" });
    expect(result.current.progress?.codeCopy).toBe("failed");
  });

  it("shows a device code the native side copied, without writing it again", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { result } = await mount("copilot");

    emit({
      providerId: "copilot",
      phase: "waiting-browser",
      authLink: "https://github.com/login/device",
      userCode: "FIXT-0020",
      userCodeCopied: true,
    });
    expect(result.current.progress).toMatchObject({ userCode: "FIXT-0020", codeCopy: "copied" });
    await act(async () => {});
    expect(writeText).not.toHaveBeenCalled();
    expect(result.current.progress?.codeCopy).toBe("copied");
  });

  it("tries the page copy when the native copy did not work", async () => {
    const writeText = vi.fn().mockRejectedValue(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { result } = await mount("copilot");

    emit({
      providerId: "copilot",
      phase: "waiting-browser",
      authLink: "https://github.com/login/device",
      userCode: "FIXT-0021",
      userCodeCopied: false,
    });
    expect(result.current.progress?.codeCopy).toBe("pending");
    expect(writeText).toHaveBeenCalledWith("FIXT-0021");
    await waitFor(() => expect(result.current.progress?.codeCopy).toBe("failed"));
  });

  it("maps phases to the upstream wording keys", () => {
    expect(loginPhaseLabelKey("requesting")).toBe("LoginPhaseRequesting");
    expect(loginPhaseLabelKey("waiting-browser")).toBe("LoginPhaseWaitingBrowser");
  });
});
