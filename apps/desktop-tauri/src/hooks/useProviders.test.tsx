import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const tauriMocks = vi.hoisted(() => ({
  getCachedProviders: vi.fn(),
  refreshProviders: vi.fn(),
  refreshProvidersIfStale: vi.fn(),
}));

const eventMocks = vi.hoisted(() => ({
  listen: vi.fn(),
  listeners: new Map<string, Array<(event: { payload: unknown }) => void>>(),
}));

vi.mock("../lib/tauri", () => tauriMocks);

vi.mock("@tauri-apps/api/event", () => eventMocks);

import { useProviders } from "./useProviders";
import { makeRateWindow, makeUsageSnapshot } from "../test/fixtures";
import type { ProviderUsageSnapshot } from "../types/bridge";

function provider(id: string, usedPercent = 20): ProviderUsageSnapshot {
  return makeUsageSnapshot(id, {
    primary: makeRateWindow(usedPercent),
    selectedMetric: makeRateWindow(usedPercent),
    primaryLabel: "Session",
    sourceLabel: "CLI",
    updatedAt: new Date().toISOString(),
    fetchDurationMs: null,
  });
}

function providerResettingAt(id: string, resetsAt: string): ProviderUsageSnapshot {
  const snapshot = provider(id);
  return { ...snapshot, primary: { ...snapshot.primary, resetsAt } };
}

const DAY_MS = 24 * 60 * 60 * 1_000;

function emitProviderEvent(event: string, payload: unknown) {
  for (const listener of eventMocks.listeners.get(event) ?? []) {
    listener({ payload });
  }
}

describe("useProviders", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    eventMocks.listeners.clear();
    tauriMocks.getCachedProviders.mockResolvedValue([]);
    tauriMocks.refreshProviders.mockResolvedValue(undefined);
    tauriMocks.refreshProvidersIfStale.mockResolvedValue(undefined);
    eventMocks.listen.mockImplementation(
      (event: string, handler: (event: { payload: unknown }) => void) => {
        const listeners = eventMocks.listeners.get(event) ?? [];
        listeners.push(handler);
        eventMocks.listeners.set(event, listeners);
        return Promise.resolve(() => {});
      },
    );
  });

  it("uses stale-aware refresh on mount", async () => {
    renderHook(() => useProviders());

    await waitFor(() => {
      expect(tauriMocks.refreshProvidersIfStale).toHaveBeenCalledTimes(1);
    });
    expect(tauriMocks.refreshProviders).not.toHaveBeenCalled();
  });

  it("can defer the stale-aware refresh on mount", async () => {
    vi.useFakeTimers();
    try {
      renderHook(() => useProviders({ initialRefreshDelayMs: 250 }));

      expect(tauriMocks.refreshProvidersIfStale).not.toHaveBeenCalled();

      await act(async () => {
        vi.advanceTimersByTime(249);
      });
      expect(tauriMocks.refreshProvidersIfStale).not.toHaveBeenCalled();

      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      expect(tauriMocks.refreshProvidersIfStale).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("can subscribe to cached data and events without refreshing on mount", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([provider("cached", 15)]);

    const { result } = renderHook(() => useProviders({ refreshOnMount: false }));

    await waitFor(() => {
      expect(result.current.providers.map((snapshot) => snapshot.providerId)).toEqual([
        "cached",
      ]);
    });
    expect(tauriMocks.refreshProvidersIfStale).not.toHaveBeenCalled();

    act(() => {
      emitProviderEvent("provider-updated", provider("live", 30));
      emitProviderEvent("refresh-complete", {
        providerCount: 1,
        errorCount: 0,
      });
    });

    expect(result.current.providers.map((snapshot) => snapshot.providerId)).toEqual([
      "cached",
      "live",
    ]);
  });

  it("reloads cached provider presentation when settings change", async () => {
    const visible = provider("codex");
    visible.extraRateWindows = [
      {
        fallbackLane: false,
        id: "codex-spark",
        title: "Spark",
        window: visible.primary,
      },
    ];
    tauriMocks.getCachedProviders.mockResolvedValueOnce([visible]);

    const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
    await waitFor(() => expect(result.current.providers[0]?.extraRateWindows).toHaveLength(1));

    tauriMocks.getCachedProviders.mockResolvedValueOnce([provider("codex")]);
    act(() => emitProviderEvent("settings-changed", undefined));

    await waitFor(() => expect(result.current.providers[0]?.extraRateWindows).toHaveLength(0));
    expect(tauriMocks.getCachedProviders).toHaveBeenCalledTimes(2);
  });

  it("drops providers the backend pruned when settings change", async () => {
    tauriMocks.getCachedProviders.mockResolvedValueOnce([provider("codex"), provider("claude")]);

    const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
    await waitFor(() => expect(result.current.providers).toHaveLength(2));

    tauriMocks.getCachedProviders.mockResolvedValueOnce([provider("claude")]);
    act(() => emitProviderEvent("settings-changed", undefined));

    await waitFor(() =>
      expect(result.current.providers.map((snapshot) => snapshot.providerId)).toEqual([
        "claude",
      ]),
    );
  });

  it("discards queued pre-change snapshots before reloading settings presentation", async () => {
    vi.useFakeTimers();
    try {
      tauriMocks.getCachedProviders.mockResolvedValueOnce([provider("codex")]);
      const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
      await act(async () => {});

      const visible = provider("codex", 30);
      visible.extraRateWindows = [
        { id: "codex-spark", title: "Spark", window: visible.primary, fallbackLane: false },
      ];
      tauriMocks.getCachedProviders.mockResolvedValueOnce([provider("codex", 40)]);

      await act(async () => {
        emitProviderEvent("provider-updated", visible);
        emitProviderEvent("settings-changed", undefined);
      });
      await act(async () => {
        vi.advanceTimersByTime(80);
      });

      expect(result.current.providers[0]?.primary.usedPercent).toBe(40);
      expect(result.current.providers[0]?.extraRateWindows).toHaveLength(0);

      act(() => emitProviderEvent("provider-updated", provider("codex", 50)));
      act(() => vi.advanceTimersByTime(80));
      expect(result.current.providers[0]?.primary.usedPercent).toBe(50);
    } finally {
      vi.useRealTimers();
    }
  });

  it("applies post-change events after a pending settings cache reload", async () => {
    let resolveReload!: (snapshots: ProviderUsageSnapshot[]) => void;
    tauriMocks.getCachedProviders
      .mockResolvedValueOnce([provider("codex", 20)])
      .mockImplementationOnce(
        () =>
          new Promise<ProviderUsageSnapshot[]>((resolve) => {
            resolveReload = resolve;
          }),
      );
    const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
    await waitFor(() => expect(result.current.providers[0]?.primary.usedPercent).toBe(20));

    act(() => {
      emitProviderEvent("settings-changed", undefined);
      emitProviderEvent("provider-updated", provider("codex", 50));
    });
    await act(async () => {
      resolveReload([provider("codex", 40)]);
    });

    expect(result.current.providers[0]?.primary.usedPercent).toBe(50);
  });

  it("ignores an initial cache response superseded by a settings reload", async () => {
    let resolveInitial!: (snapshots: ProviderUsageSnapshot[]) => void;
    tauriMocks.getCachedProviders
      .mockImplementationOnce(
        () =>
          new Promise<ProviderUsageSnapshot[]>((resolve) => {
            resolveInitial = resolve;
          }),
      )
      .mockResolvedValueOnce([provider("codex", 40)]);
    const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
    await waitFor(() =>
      expect(eventMocks.listeners.get("settings-changed")).toHaveLength(1),
    );

    await act(async () => {
      emitProviderEvent("settings-changed", undefined);
      emitProviderEvent("provider-updated", provider("codex", 50));
    });
    await act(async () => {
      resolveInitial([provider("codex", 20)]);
    });

    expect(result.current.providers[0]?.primary.usedPercent).toBe(50);
  });

  it("does not leave event batching paused when an effect restarts during reload", async () => {
    vi.useFakeTimers();
    try {
      tauriMocks.getCachedProviders
        .mockResolvedValueOnce([provider("codex", 20)])
        .mockImplementationOnce(() => new Promise<ProviderUsageSnapshot[]>(() => {}))
        .mockResolvedValueOnce([provider("codex", 30)]);
      const { result, rerender } = renderHook(
        ({ delay }) =>
          useProviders({
            refreshOnMount: false,
            initialRefreshDelayMs: delay,
          }),
        { initialProps: { delay: 0 } },
      );
      await act(async () => {});

      act(() => emitProviderEvent("settings-changed", undefined));
      rerender({ delay: 1 });
      await act(async () => {});
      act(() => emitProviderEvent("provider-updated", provider("codex", 50)));
      act(() => vi.advanceTimersByTime(80));

      expect(result.current.providers[0]?.primary.usedPercent).toBe(50);
    } finally {
      vi.useRealTimers();
    }
  });

  it("manual refresh uses forced refresh", async () => {
    const { result } = renderHook(() => useProviders());

    await waitFor(() => {
      expect(tauriMocks.refreshProvidersIfStale).toHaveBeenCalledTimes(1);
    });

    act(() => {
      result.current.refresh();
    });

    expect(tauriMocks.refreshProviders).toHaveBeenCalledTimes(1);
  });

  it("allows another manual refresh after one resolves without events", async () => {
    const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
    await waitFor(() => expect(result.current.hasLoadedCache).toBe(true));

    // A skipped or superseded refresh resolves without refresh-complete.
    await act(async () => {
      result.current.refresh();
    });
    await act(async () => {
      result.current.refresh();
    });

    expect(tauriMocks.refreshProviders).toHaveBeenCalledTimes(2);
  });

  it("ends the busy state when the last provider is disabled mid-refresh", async () => {
    tauriMocks.getCachedProviders.mockResolvedValueOnce([provider("codex")]);
    const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
    await waitFor(() => expect(result.current.providers).toHaveLength(1));

    act(() => emitProviderEvent("refresh-started", { providerIds: ["codex"] }));
    expect(result.current.isRefreshing).toBe(true);

    // Disabling codex prunes it from the cache; the superseded batch sends no
    // refresh-complete, and the follow-up with no providers sends 0/0.
    tauriMocks.getCachedProviders.mockResolvedValueOnce([]);
    await act(async () => {
      emitProviderEvent("settings-changed", undefined);
    });
    act(() =>
      emitProviderEvent("refresh-complete", { providerCount: 0, errorCount: 0 }),
    );

    expect(result.current.isRefreshing).toBe(false);
    expect(result.current.providers).toEqual([]);
  });

  it("reports cached data when cached providers are loaded", async () => {
    tauriMocks.getCachedProviders.mockResolvedValue([
      {
        providerId: "codex",
        displayName: "Codex",
        primary: {
          usedPercent: 25,
          remainingPercent: 75,
          windowMinutes: null,
          resetsAt: null,
          resetDescription: null,
          isExhausted: false,
          reservePercent: null,
          reserveDescription: null,
        },
        primaryLabel: "Session",
        secondary: null,
        secondaryLabel: null,
        modelSpecific: null,
        tertiary: null,
        extraRateWindows: [],
        cost: null,
        planName: null,
        accountEmail: null,
        sourceLabel: "CLI",
        updatedAt: new Date().toISOString(),
        error: null,
        errorState: "ready",
        pace: null,
        accountOrganization: null,
        trayStatusLabel: "25%",
        fetchDurationMs: null,
      },
    ]);

    const { result } = renderHook(() => useProviders());

    await waitFor(() => {
      expect(result.current.hasCachedData).toBe(true);
    });
    expect(result.current.hasLoadedCache).toBe(true);
  });

  it("reports cache readiness even when no providers are cached", async () => {
    const { result } = renderHook(() => useProviders());

    expect(result.current.hasLoadedCache).toBe(false);
    await waitFor(() => {
      expect(result.current.hasLoadedCache).toBe(true);
    });
    expect(result.current.hasCachedData).toBe(false);
  });

  it("coalesces streamed provider updates into one state change", async () => {
    vi.useFakeTimers();
    try {
      const { result } = renderHook(() => useProviders());

      act(() => {
        emitProviderEvent("provider-updated", provider("codex", 10));
        emitProviderEvent("provider-updated", provider("claude", 30));
        emitProviderEvent("provider-updated", provider("codex", 45));
      });

      expect(result.current.providers).toHaveLength(0);

      await act(async () => {
        vi.advanceTimersByTime(79);
      });
      expect(result.current.providers).toHaveLength(0);

      await act(async () => {
        vi.advanceTimersByTime(1);
      });

      expect(result.current.providers.map((snapshot) => snapshot.providerId)).toEqual([
        "codex",
        "claude",
      ]);
      expect(result.current.providers[0].primary.usedPercent).toBe(45);
    } finally {
      vi.useRealTimers();
    }
  });

  it("flushes pending provider updates when refresh completes", async () => {
    const { result } = renderHook(() => useProviders());
    await waitFor(() => {
      expect(result.current.hasLoadedCache).toBe(true);
    });

    vi.useFakeTimers();
    try {
      act(() => {
        emitProviderEvent("refresh-started", { providerIds: ["codex"] });
        emitProviderEvent("provider-updated", provider("codex", 10));
        emitProviderEvent("refresh-complete", {
          providerCount: 1,
          errorCount: 0,
        });

      });

      expect(result.current.providers.map((snapshot) => snapshot.providerId)).toEqual([
        "codex",
      ]);
      expect(result.current.isRefreshing).toBe(false);
      expect(result.current.lastRefresh).toEqual({
        providerCount: 1,
        errorCount: 0,
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("refreshes once the soonest reset has passed", async () => {
    vi.useFakeTimers({ now: new Date("2026-10-01T00:00:00Z") });
    try {
      tauriMocks.getCachedProviders.mockResolvedValue([
        providerResettingAt("codex", "2026-10-01T00:10:00Z"),
      ]);
      const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
      await act(async () => {});
      expect(result.current.providers).toHaveLength(1);

      // The timer waits one second past the reset.
      await act(async () => {
        vi.advanceTimersByTime(10 * 60_000);
      });
      expect(tauriMocks.refreshProviders).not.toHaveBeenCalled();

      await act(async () => {
        vi.advanceTimersByTime(1_000);
      });
      expect(tauriMocks.refreshProviders).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("waits for a reset beyond the 32-bit timer limit instead of refreshing at once", async () => {
    vi.useFakeTimers({ now: new Date("2026-10-01T00:00:00Z") });
    try {
      // 30 days is past the 2^31 - 1 ms (about 24.8 days) that setTimeout can
      // hold. A longer delay runs at once, which forced a refresh on every
      // provider update.
      tauriMocks.getCachedProviders.mockResolvedValue([
        providerResettingAt("cursor", "2026-10-31T00:00:00Z"),
      ]);
      const { result } = renderHook(() => useProviders({ refreshOnMount: false }));
      await act(async () => {});
      expect(result.current.providers).toHaveLength(1);

      await act(async () => {
        vi.advanceTimersByTime(60_000);
      });
      expect(tauriMocks.refreshProviders).not.toHaveBeenCalled();

      // A fresh snapshot with the same reset re-arms the timer; it must still wait.
      act(() => {
        emitProviderEvent("provider-updated", providerResettingAt("cursor", "2026-10-31T00:00:00Z"));
      });
      await act(async () => {
        vi.advanceTimersByTime(80);
      });
      await act(async () => {
        vi.advanceTimersByTime(25 * DAY_MS);
      });
      expect(tauriMocks.refreshProviders).not.toHaveBeenCalled();

      await act(async () => {
        vi.advanceTimersByTime(5 * DAY_MS - 60_080);
      });
      expect(tauriMocks.refreshProviders).not.toHaveBeenCalled();

      await act(async () => {
        vi.advanceTimersByTime(1_000);
      });
      expect(tauriMocks.refreshProviders).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("clears each provider from refresh state as it completes", async () => {
    const { result } = renderHook(() =>
      useProviders({ refreshOnMount: false }),
    );
    await waitFor(() => expect(result.current.hasLoadedCache).toBe(true));

    act(() =>
      emitProviderEvent("refresh-started", {
        providerIds: ["codex", "claude"],
      }),
    );
    expect([...result.current.refreshingProviderIds]).toEqual(["codex", "claude"]);

    act(() => emitProviderEvent("provider-updated", provider("codex", 10)));
    expect([...result.current.refreshingProviderIds]).toEqual(["claude"]);
    expect(result.current.isRefreshing).toBe(true);

    act(() =>
      emitProviderEvent("refresh-complete", {
        providerCount: 2,
        errorCount: 0,
      }),
    );
    expect(result.current.refreshingProviderIds.size).toBe(0);
    expect(result.current.isRefreshing).toBe(false);
  });
});
