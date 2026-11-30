import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  listen: vi.fn(),
  getCurrentSurfaceState: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("../lib/tauri", () => ({
  getCurrentSurfaceState: mocks.getCurrentSurfaceState,
}));

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

const settingsEvent = (tab: string) => ({
  payload: { mode: "settings", previous: "hidden", target: { kind: "settings", tab } },
});

describe("useSurfaceSnapshot", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.clearAllMocks();
  });

  it.each([
    ["a repeated event", "about", "about", "general"],
    ["an event whose unknown tab normalizes to the current one", "general", "no-such-tab", "about"],
  ])(
    "drops an initial read that started before %s",
    async (_case, firstTab, repeatTab, staleTab) => {
      let handler: ((event: unknown) => void) | undefined;
      const listening = deferred<() => void>();
      mocks.listen.mockImplementation((_name: string, callback: (event: unknown) => void) => {
        handler = callback;
        return listening.promise;
      });
      const read = deferred<unknown>();
      mocks.getCurrentSurfaceState.mockReturnValue(read.promise);

      const { useSurfaceSnapshot } = await import("./useSurfaceSnapshot");
      const { result } = renderHook(() => useSurfaceSnapshot());

      act(() => handler!(settingsEvent(firstTab)));
      await act(async () => {
        listening.resolve(() => {});
        await listening.promise;
      });
      expect(mocks.getCurrentSurfaceState).toHaveBeenCalledTimes(1);

      // Arrives while the initial read is in flight and changes nothing visible.
      act(() => handler!(settingsEvent(repeatTab)));
      await act(async () => {
        read.resolve({ mode: "settings", target: { kind: "settings", tab: staleTab } });
        await read.promise;
      });

      expect(result.current).toEqual({
        mode: "settings",
        target: { kind: "settings", tab: firstTab },
      });
    },
  );
});
