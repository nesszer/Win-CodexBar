import { useCallback, useEffect, useRef, useState } from "react";
import type { ProviderUsageSnapshot } from "../types/bridge";
import { useTauriEvent } from "./useTauriEvent";
import { EVENTS } from "../types/generated/bridgeNames";

export const CLAUDE_PROVIDER_ID = "claude";

/**
 * Shared loader behind the Claude account rows on the Overview. Reloads when a
 * Claude refresh finishes, Claude's snapshot changes, or settings change.
 * `read` must be a stable function: a new one on each render reloads each time.
 */
export function useClaudeOverviewAccounts<T extends object>(
  read: () => Promise<T>,
  empty: T,
  enabled: boolean,
) {
  const [view, setView] = useState<T | null>(null);
  const requestRef = useRef(0);

  const load = useCallback(async () => {
    const request = ++requestRef.current;
    try {
      const next = await read();
      if (request !== requestRef.current) return;
      setView(next);
    } catch {
      // Keep the last good view. A failed read leaves the plain Claude card in place.
    }
  }, [read]);

  const reload = useCallback(() => {
    if (enabled) void load();
  }, [enabled, load]);

  useEffect(() => {
    if (enabled) {
      void load();
      return;
    }
    // Disabled: drop the view so re-enabling never shows removed accounts, and
    // invalidate any load still in flight so it cannot set the view afterwards.
    requestRef.current += 1;
    setView(null);
  }, [enabled, load]);

  useTauriEvent<ProviderUsageSnapshot>(
    EVENTS.PROVIDER_UPDATED,
    (event) => {
      if (event.payload.providerId === CLAUDE_PROVIDER_ID) reload();
    },
    [reload],
  );
  useTauriEvent(EVENTS.REFRESH_COMPLETE, reload, [reload]);
  useTauriEvent(EVENTS.SETTINGS_CHANGED, reload, [reload]);

  return { accounts: { ...(view ?? empty), loaded: view !== null }, reload };
}
