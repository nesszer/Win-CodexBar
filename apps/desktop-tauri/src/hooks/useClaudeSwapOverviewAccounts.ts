import { useCallback, useEffect, useRef, useState } from "react";
import type { ClaudeSwapOverviewAccountsBridge, ProviderUsageSnapshot } from "../types/bridge";
import { getClaudeSwapOverviewAccounts } from "../lib/tauri";
import { useTauriEvent } from "./useTauriEvent";
import { EVENTS } from "../types/generated/bridgeNames";


const CLAUDE_PROVIDER_ID = "claude";

const EMPTY: ClaudeSwapOverviewAccountsBridge = {
  accounts: [],
  usage: {},
  showCurrentLogin: false,
};

/**
 * claude-swap/tcr pool accounts and their last recorded usage, for the Overview
 * account rows. The read is cache-only: the shell fills the cache whenever it
 * reads the pool, so this hook never starts a fetch. Reloads when the cache
 * changes, when a Claude refresh finishes or Claude's snapshot changes, or when
 * settings change.
 */
export function useClaudeSwapOverviewAccounts({ enabled = true }: { enabled?: boolean } = {}) {
  const [view, setView] = useState<ClaudeSwapOverviewAccountsBridge | null>(null);
  const requestRef = useRef(0);

  const load = useCallback(async () => {
    const request = ++requestRef.current;
    try {
      const next = await getClaudeSwapOverviewAccounts();
      if (request !== requestRef.current) return;
      setView(next);
    } catch {
      // Keep the last good view. A failed read leaves the plain Claude card in place.
    }
  }, []);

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

  useTauriEvent(
    EVENTS.CLAUDE_SWAP_USAGE_UPDATED,
    () => {
      if (enabled) void load();
    },
    [enabled, load],
  );

  useTauriEvent<ProviderUsageSnapshot>(
    EVENTS.PROVIDER_UPDATED,
    (event) => {
      if (enabled && event.payload.providerId === CLAUDE_PROVIDER_ID) void load();
    },
    [enabled, load],
  );

  useTauriEvent(
    EVENTS.REFRESH_COMPLETE,
    () => {
      if (enabled) void load();
    },
    [enabled, load],
  );

  useTauriEvent(
    EVENTS.SETTINGS_CHANGED,
    () => {
      if (enabled) void load();
    },
    [enabled, load],
  );

  return { ...(view ?? EMPTY), loaded: view !== null };
}
