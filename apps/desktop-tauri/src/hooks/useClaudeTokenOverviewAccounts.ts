import { getProviderAccountUsage, getTokenAccounts } from "../lib/tauri";
import type { ClaudeTokenOverviewAccounts } from "../lib/overviewAccountRows";
import { CLAUDE_PROVIDER_ID, useClaudeOverviewAccounts } from "./useClaudeOverviewAccounts";

const EMPTY: ClaudeTokenOverviewAccounts = { accounts: [], usage: {} };

async function readTokenAccounts(): Promise<ClaudeTokenOverviewAccounts> {
  const [tokens, usage] = await Promise.all([
    getTokenAccounts(CLAUDE_PROVIDER_ID),
    getProviderAccountUsage(CLAUDE_PROVIDER_ID),
  ]);
  // The backend marks no account active when Automatic leaves the selected cookie account inactive.
  const inactive = tokens.accounts.every((account) => account.isActive === false);
  return {
    accounts: inactive ? [] : tokens.accounts.map((account) => ({ id: account.id, label: account.label })),
    usage: usage.accounts,
  };
}

/**
 * Saved Claude token accounts plus each account's cached last usage, for the
 * Overview account rows. Both reads are cache-only. Reloads when a Claude
 * refresh finishes or Claude's snapshot changes. Token edits emit no event, so
 * they show up on the next refresh.
 */
export function useClaudeTokenOverviewAccounts({ enabled = true }: { enabled?: boolean } = {}) {
  return useClaudeOverviewAccounts(readTokenAccounts, EMPTY, enabled).accounts;
}
