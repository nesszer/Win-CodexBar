import type { AccountUsageSnapshot } from "../generated/AccountUsageSnapshot";
import type { ClaudeAccountState } from "../generated/ClaudeAccountState";
import type { ClaudeSwapHistoricalUsageDto } from "../generated/ClaudeSwapHistoricalUsageDto";
import type { ClaudeSwapScopedWindowDto } from "../generated/ClaudeSwapScopedWindowDto";
import type { ClaudeSwapSpendWindowDto } from "../generated/ClaudeSwapSpendWindowDto";
import type { ClaudeSwapUsageWindowDto } from "../generated/ClaudeSwapUsageWindowDto";
import type { CodexAccountsStateBridge as GeneratedCodexAccountsStateBridge } from "../generated/CodexAccountsStateBridge";
import type { CreditsBalanceSnapshot } from "../generated/CreditsBalanceSnapshot";
import type { GrokAccountUsage } from "../generated/GrokAccountUsage";
import type { GrokUsageStatus } from "../generated/GrokUsageStatus";
import type { UsageWindowSnapshot } from "../generated/UsageWindowSnapshot";
import type { CostSnapshotBridge, SubscriptionMetadataSnapshot } from "./usage";

// ── Codex, Claude, Grok and claude-swap account types ───────────────
// Generated from Rust by ts-rs; the CI drift gate keeps them in sync.

export type { ClaudeAccountUsage } from "../generated/ClaudeAccountUsage";
export type { ClaudeAccountWindow } from "../generated/ClaudeAccountWindow";
export type { ClaudeReconciliationSnapshot } from "../generated/ClaudeReconciliationSnapshot";
export type { ClaudeReconciliationStatus } from "../generated/ClaudeReconciliationStatus";
export type { ClaudeSwapAccount } from "../generated/ClaudeSwapAccount";
export type { ClaudeSwapAccountAction } from "../generated/ClaudeSwapAccountAction";
export type { ClaudeSwapAccountSource } from "../generated/ClaudeSwapAccountSource";
export type { ClaudeSwapAccountsState } from "../generated/ClaudeSwapAccountsState";
export type { CodexAccount } from "../generated/CodexAccount";
export type { CodexAccountSource } from "../generated/CodexAccountSource";
export type { CodexSwitchResult } from "../generated/CodexSwitchResult";
export type { GrokAccount } from "../generated/GrokAccount";
export type { GrokAccountUsage } from "../generated/GrokAccountUsage";
export type { GrokUsageStatus } from "../generated/GrokUsageStatus";
export type { HookRulePayload } from "../generated/HookRulePayload";
export type { HooksConfigSave } from "../generated/HooksConfigSave";
export type { HooksConfigSnapshot } from "../generated/HooksConfigSnapshot";

export type CodexUsageWindow = UsageWindowSnapshot;

export type CodexCreditsBalance = CreditsBalanceSnapshot;

/**
 * The wire still sends the core `CostSnapshot` (snake_case) and
 * `SubscriptionMetadata` here; the UI reads them as the bridge shapes.
 */
export type CodexAccountUsageSnapshot = Omit<AccountUsageSnapshot, "cost" | "subscription"> & {
  /** Persisted account-scoped extra-usage cost, when available. */
  cost?: CostSnapshotBridge | null;
  subscription?: SubscriptionMetadataSnapshot | null;
};

export type CodexAccountsStateBridge = Omit<GeneratedCodexAccountsStateBridge, "snapshots"> & {
  snapshots: Record<string, CodexAccountUsageSnapshot>;
};

export type ClaudeAccount = ClaudeAccountState;

/** Grok usage as the UI holds it: `"loading"` is set locally while a fetch runs, never sent by Rust. */
export type GrokAccountUsageState = Omit<GrokAccountUsage, "status"> & {
  status: GrokUsageStatus | "loading";
};

/** One source-issued usage window from the external claude-swap adapter. */
export type ClaudeSwapUsageWindow = ClaudeSwapUsageWindowDto;

export type ClaudeSwapScopedWindow = ClaudeSwapScopedWindowDto;

export type ClaudeSwapSpendWindow = ClaudeSwapSpendWindowDto;

/** Source-reported historical usage. It never drives current provider state. */
export type ClaudeSwapHistoricalUsage = ClaudeSwapHistoricalUsageDto;

// ── Hooks (Settings > Hooks; Rust `commands/hooks.rs`) ────────────────

/** The seven hook events, in the macOS picker order (`HookEventType.allCases`). */
export const HOOK_EVENT_TYPES = [
  "quota_low",
  "quota_reached",
  "quota_reset",
  "usage_updated",
  "provider_unavailable",
  "provider_recovered",
  "refresh_failed",
] as const;

export type HookEventType = (typeof HOOK_EVENT_TYPES)[number];
