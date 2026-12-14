import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { GrokAccount, GrokAccountUsageState, ProviderUsageSnapshot } from "../types/bridge";
import {
  grokAccountFetch,
  grokAccountsList,
} from "../lib/tauri";
import { EVENTS } from "../types/generated/bridgeNames";

export function useGrokAccounts({ reloadOnFocus = false }: { reloadOnFocus?: boolean } = {}) {
  const [accounts, setAccounts] = useState<GrokAccount[]>([]);
  const [usage, setUsage] = useState<Record<string, GrokAccountUsageState>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const mounted = useRef(false);
  const reloadSequence = useRef(0);
  const mutationInFlight = useRef(false);

  const reportError = useCallback((value: unknown, sequence = reloadSequence.current) => {
    if (mounted.current && sequence === reloadSequence.current) setError(String(value));
  }, []);

  // Resolves false only when the reload failed. A reload superseded by a newer
  // one (e.g. a provider-updated event) is not a failure; the newer one applies.
  const reload = useCallback(async () => {
    const sequence = ++reloadSequence.current;
    try {
      const next = await grokAccountsList();
      if (!mounted.current || sequence !== reloadSequence.current) return true;
      setAccounts(next);
      setError(null);
      setUsage((previous) => Object.fromEntries(next.map((account) => [account.id, {
        ...(previous[account.id] ?? { usageAvailable: false, usedPercent: null, plan: null, windowMinutes: null, resetsAt: null }), status: "loading",
      }])));
      await Promise.all(
        next.map(async (account) => {
          let snapshot: GrokAccountUsageState;
          try {
            snapshot = await grokAccountFetch(account.id);
          } catch {
            snapshot = { status: "failed", usageAvailable: false, usedPercent: null, plan: null, windowMinutes: null, resetsAt: null };
          }
          if (mounted.current && sequence === reloadSequence.current) {
            setUsage((previous) => ({ ...previous, [account.id]: snapshot }));
          }
        }),
      );
      return true;
    } catch (value) {
      if (sequence !== reloadSequence.current) return true;
      reportError(value, sequence);
      return false;
    }
  }, [reportError]);

  useEffect(() => {
    mounted.current = true;
    const refresh = () => void reload();
    refresh();
    const unlisten = listen(EVENTS.GROK_ACCOUNTS_UPDATED, refresh);
    const unlistenProvider = listen<ProviderUsageSnapshot>(EVENTS.PROVIDER_UPDATED, ({ payload }) => {
      if (payload.providerId === "grok") refresh();
    });
    if (reloadOnFocus) window.addEventListener("focus", refresh);
    return () => {
      mounted.current = false;
      if (reloadOnFocus) window.removeEventListener("focus", refresh);
      void unlisten.then((dispose) => dispose()).catch(() => {});
      void unlistenProvider.then((dispose) => dispose()).catch(() => {});
    };
  }, [reload, reloadOnFocus, reportError]);

  const run = useCallback(
    async (
      operation: () => Promise<void>,
      onSuccess?: () => void,
      onFinally?: () => void,
    ) => {
      if (mutationInFlight.current) return false;
      mutationInFlight.current = true;
      setBusy(true);
      setError(null);
      try {
        await operation();
        if (!(await reload())) return false;
        if (mounted.current) onSuccess?.();
        return true;
      } catch (value) {
        reportError(value);
        return false;
      } finally {
        mutationInFlight.current = false;
        if (mounted.current) {
          setBusy(false);
          onFinally?.();
        }
      }
    },
    [reload, reportError],
  );

  return { accounts, usage, busy, error, reportError, reload, run };
}
