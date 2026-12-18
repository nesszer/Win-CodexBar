import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getSystemTheme } from "../lib/tauri";
import {
  resolveTheme,
  SYSTEM_THEME_FIRST_READ_TIMEOUT_MS,
  useResolvedTheme,
  useTheme,
} from "./useTheme";
import type { ThemePreference } from "../types/bridge";

vi.mock("../lib/tauri", () => ({ getSystemTheme: vi.fn() }));

const shellListeners = new Map<string, () => void>();
const unlistenShell = vi.fn();
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((event: string, handler: () => void) => {
    shellListeners.set(event, handler);
    return Promise.resolve(() => {
      shellListeners.delete(event);
      unlistenShell();
    });
  }),
}));

const mockedGetSystemTheme = vi.mocked(getSystemTheme);

/** The webview's own media query, which every pinned window reports as dark. */
function stubMediaQuery(lightPreferred: boolean) {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(prefers-color-scheme: light)" && lightPreferred,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
}

function setTauriBridge(present: boolean) {
  if (present) {
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      value: {},
      configurable: true,
      writable: true,
    });
  } else {
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  }
}

beforeEach(() => {
  mockedGetSystemTheme.mockReset();
  document.documentElement.removeAttribute("data-theme");
});

afterEach(() => {
  cleanup();
  setTauriBridge(false);
  vi.unstubAllGlobals();
});

describe("resolveTheme", () => {
  it("uses the OS light preference in auto mode", () => {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: query === "(prefers-color-scheme: light)",
    }));

    expect(resolveTheme("auto")).toBe("light");

    vi.unstubAllGlobals();
  });

  it("falls back to dark in auto mode when light is not preferred", () => {
    vi.stubGlobal("matchMedia", () => ({ matches: false }));

    expect(resolveTheme("auto")).toBe("dark");

    vi.unstubAllGlobals();
  });

  it("takes the system signal from the caller when one is given", () => {
    expect(resolveTheme("auto", true)).toBe("light");
    expect(resolveTheme("auto", false)).toBe("dark");
    expect(resolveTheme("light", false)).toBe("light");
    expect(resolveTheme("dark", true)).toBe("dark");
  });
});

describe("useTheme", () => {
  it("applies the Windows app theme under Tauri when following the system", async () => {
    setTauriBridge(true);
    stubMediaQuery(false);
    mockedGetSystemTheme.mockResolvedValue("light");

    renderHook(() => useTheme("auto", { followSystem: true }));

    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("light"));
    expect(document.documentElement.style.colorScheme).toBe("light");
    expect(mockedGetSystemTheme).toHaveBeenCalled();
  });

  it("keeps the media query for windows that do not follow the system", async () => {
    setTauriBridge(true);
    stubMediaQuery(false);
    mockedGetSystemTheme.mockResolvedValue("light");

    renderHook(() => useTheme("auto"));

    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(mockedGetSystemTheme).not.toHaveBeenCalled();
  });

  it("uses the media query when following the system outside Tauri", () => {
    setTauriBridge(false);
    stubMediaQuery(true);

    renderHook(() => useTheme("auto", { followSystem: true }));

    expect(document.documentElement.dataset.theme).toBe("light");
    expect(mockedGetSystemTheme).not.toHaveBeenCalled();
  });

  it("ignores the system theme for explicit overrides", () => {
    setTauriBridge(true);
    mockedGetSystemTheme.mockResolvedValue("light");

    renderHook(() => useTheme("dark", { followSystem: true }));

    expect(document.documentElement.dataset.theme).toBe("dark");
    expect(mockedGetSystemTheme).not.toHaveBeenCalled();
  });

  it("re-reads the Windows theme when settings change", async () => {
    setTauriBridge(true);
    mockedGetSystemTheme.mockResolvedValueOnce("dark").mockResolvedValueOnce("light");

    renderHook(() => useTheme("auto", { followSystem: true }));
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("dark"));

    act(() => {
      window.dispatchEvent(new Event("codexbar:settings-updated"));
    });

    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("light"));
    expect(mockedGetSystemTheme).toHaveBeenCalledTimes(2);
  });

  it("re-reads the Windows theme when the window regains focus", async () => {
    setTauriBridge(true);
    mockedGetSystemTheme.mockResolvedValueOnce("dark").mockResolvedValueOnce("light");

    renderHook(() => useTheme("auto", { followSystem: true }));
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("dark"));

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });

    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("light"));
  });

  it("does not let an older read that finishes last replace a newer one", async () => {
    setTauriBridge(true);
    let resolveFirst: (theme: "light" | "dark") => void = () => {};
    mockedGetSystemTheme
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            resolveFirst = resolve;
          }),
      )
      .mockResolvedValueOnce("light");

    renderHook(() => useTheme("auto", { followSystem: true }));
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe("light"));

    await act(async () => {
      resolveFirst("dark");
      await Promise.resolve();
    });

    expect(document.documentElement.dataset.theme).toBe("light");
  });
});

describe("useResolvedTheme", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("returns an explicit preference at once without reading Windows", () => {
    mockedGetSystemTheme.mockResolvedValue("dark");

    expect(renderHook(() => useResolvedTheme("light")).result.current).toBe("light");
    expect(renderHook(() => useResolvedTheme("dark")).result.current).toBe("dark");
    expect(mockedGetSystemTheme).not.toHaveBeenCalled();
  });

  it("follows the Windows app theme under auto, pending until the first read", async () => {
    mockedGetSystemTheme.mockResolvedValue("light");

    const { result } = renderHook(() => useResolvedTheme("auto"));

    expect(result.current).toBeNull();
    await waitFor(() => expect(result.current).toBe("light"));
  });

  it("falls back to dark when the first read fails", async () => {
    mockedGetSystemTheme.mockRejectedValue(new Error("no bridge"));

    const { result } = renderHook(() => useResolvedTheme("auto"));

    await waitFor(() => expect(result.current).toBe("dark"));
  });

  it("falls back to dark when the first read does not answer in time", async () => {
    vi.useFakeTimers();
    mockedGetSystemTheme.mockReturnValue(new Promise(() => {}));

    const { result } = renderHook(() => useResolvedTheme("auto"));
    expect(result.current).toBeNull();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(SYSTEM_THEME_FIRST_READ_TIMEOUT_MS);
    });

    expect(result.current).toBe("dark");
  });

  it("keeps the last answer when a later read fails", async () => {
    mockedGetSystemTheme
      .mockResolvedValueOnce("light")
      .mockRejectedValueOnce(new Error("busy"));

    const { result } = renderHook(() => useResolvedTheme("auto"));
    await waitFor(() => expect(result.current).toBe("light"));

    await act(async () => {
      window.dispatchEvent(new Event("focus"));
      await Promise.resolve();
    });

    expect(result.current).toBe("light");
    expect(mockedGetSystemTheme).toHaveBeenCalledTimes(2);
  });

  it("re-reads Windows on the poll interval while visible", async () => {
    vi.useFakeTimers();
    mockedGetSystemTheme.mockResolvedValueOnce("light").mockResolvedValue("dark");

    const { result } = renderHook(() => useResolvedTheme("auto", { pollMs: 1_000 }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(result.current).toBe("light");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1_000);
    });

    expect(result.current).toBe("dark");
  });

  it("re-reads Windows when the window is focused or shown again", async () => {
    mockedGetSystemTheme
      .mockResolvedValueOnce("dark")
      .mockResolvedValueOnce("light")
      .mockResolvedValueOnce("dark");

    const { result } = renderHook(() => useResolvedTheme("auto"));
    await waitFor(() => expect(result.current).toBe("dark"));

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() => expect(result.current).toBe("light"));

    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await waitFor(() => expect(result.current).toBe("dark"));
  });

  it("re-reads Windows when the shell sends the refresh event (#1282)", async () => {
    setTauriBridge(true);
    mockedGetSystemTheme.mockResolvedValueOnce("dark").mockResolvedValueOnce("light");

    const { result, unmount } = renderHook(() =>
      useResolvedTheme("auto", { refreshEvent: "tray-panel-shown" }),
    );
    await waitFor(() => expect(result.current).toBe("dark"));
    await waitFor(() => expect(shellListeners.has("tray-panel-shown")).toBe(true));

    act(() => {
      shellListeners.get("tray-panel-shown")?.();
    });
    await waitFor(() => expect(result.current).toBe("light"));

    unmount();
    expect(unlistenShell).toHaveBeenCalled();
    setTauriBridge(false);
  });

  it("does not poll faster than the default without a pollMs", async () => {
    vi.useFakeTimers();
    mockedGetSystemTheme.mockResolvedValue("dark");

    renderHook(() => useResolvedTheme("auto", { refreshEvent: "tray-panel-shown" }));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(29_000);
    });

    expect(mockedGetSystemTheme).toHaveBeenCalledTimes(1);
  });

  it("resolves again when the preference changes", async () => {
    mockedGetSystemTheme.mockResolvedValue("light");

    const { result, rerender } = renderHook(
      ({ preference }: { preference: ThemePreference }) => useResolvedTheme(preference),
      { initialProps: { preference: "dark" as ThemePreference } },
    );
    expect(result.current).toBe("dark");

    rerender({ preference: "auto" });
    await waitFor(() => expect(result.current).toBe("light"));

    rerender({ preference: "dark" });
    expect(result.current).toBe("dark");
  });

  it("drops the old Automatic answer when the preference leaves and comes back", async () => {
    mockedGetSystemTheme.mockResolvedValueOnce("light");

    const { result, rerender } = renderHook(
      ({ preference }: { preference: ThemePreference }) => useResolvedTheme(preference),
      { initialProps: { preference: "auto" as ThemePreference } },
    );
    await waitFor(() => expect(result.current).toBe("light"));

    rerender({ preference: "dark" });
    let answer: (theme: "light" | "dark") => void = () => {};
    mockedGetSystemTheme.mockReturnValueOnce(
      new Promise((resolve) => {
        answer = resolve;
      }),
    );
    rerender({ preference: "auto" });

    expect(result.current).toBeNull();
    await act(async () => {
      answer("dark");
    });
    expect(result.current).toBe("dark");
  });

  it("stops reading Windows once the preference is explicit", async () => {
    vi.useFakeTimers();
    mockedGetSystemTheme.mockResolvedValue("light");

    const { rerender } = renderHook(
      ({ preference }: { preference: ThemePreference }) =>
        useResolvedTheme(preference, { pollMs: 1_000 }),
      { initialProps: { preference: "auto" as ThemePreference } },
    );
    await act(async () => {
      await vi.advanceTimersByTimeAsync(0);
    });
    rerender({ preference: "light" });
    const reads = mockedGetSystemTheme.mock.calls.length;

    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });

    expect(mockedGetSystemTheme).toHaveBeenCalledTimes(reads);
  });
});
