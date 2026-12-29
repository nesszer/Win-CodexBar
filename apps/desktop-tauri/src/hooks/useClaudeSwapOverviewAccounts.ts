import type { ClaudeSwapOverviewAccountsBridge } from "../types/bridge";
import { getClaudeSwapOverviewAccounts } from "../lib/tauri";
import { useClaudeOverviewAccounts } from "./useClaudeOverviewAccounts";
import { useTauriEvent } from "./useTauriEvent";
import { EVENTS } from "../types/generated/bridgeNames";

const EMPTY: ClaudeSwapOverviewAccountsBridge = {
  accounts: [],
  usage: {},
  showCurrentLogin: false,
};

const readSwapAccounts = () => getClaudeSwapOverviewAccounts();

/**
 * claude-swap/tcr pool accounts and their last recorded usage, for the Overview
 * account rows. The read is cache-only: the shell fills the cache whenever it
 * reads the pool, so this hook never starts a fetch. Reloads when the cache
 * changes, when a Claude refresh finishes or Claude's snapshot changes, or when
 * settings change.
 */
export function useClaudeSwapOverviewAccounts({ enabled = true }: { enabled?: boolean } = {}) {
  const { accounts, reload } = useClaudeOverviewAccounts(readSwapAccounts, EMPTY, enabled);
  useTauriEvent(EVENTS.CLAUDE_SWAP_USAGE_UPDATED, reload, [reload]);
  return accounts;
}
