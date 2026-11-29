import type { ClaudeAccountState } from "../generated/ClaudeAccountState";
import type { ClaudeSwapHistoricalUsageDto } from "../generated/ClaudeSwapHistoricalUsageDto";
import type { ClaudeSwapScopedWindowDto } from "../generated/ClaudeSwapScopedWindowDto";
import type { ClaudeSwapSpendWindowDto } from "../generated/ClaudeSwapSpendWindowDto";
import type { ClaudeSwapUsageWindowDto } from "../generated/ClaudeSwapUsageWindowDto";
import type { CreditsBalanceSnapshot } from "../generated/CreditsBalanceSnapshot";
import type { GrokAccountUsage } from "../generated/GrokAccountUsage";
import type { GrokUsageStatus } from "../generated/GrokUsageStatus";
import type { UsageWindowSnapshot } from "../generated/UsageWindowSnapshot";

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
export type { CodexAccountsStateBridge } from "../generated/CodexAccountsStateBridge";
export type { CodexAccountUsageSnapshot } from "../generated/CodexAccountUsageSnapshot";
export type { CodexSwitchResult } from "../generated/CodexSwitchResult";
export type { GrokAccount } from "../generated/GrokAccount";
export type { GrokAccountUsage } from "../generated/GrokAccountUsage";
export type { GrokUsageStatus } from "../generated/GrokUsageStatus";
export type { HookRulePayload } from "../generated/HookRulePayload";
export type { HooksConfigSave } from "../generated/HooksConfigSave";
export type { HooksConfigSnapshot } from "../generated/HooksConfigSnapshot";

export type CodexUsageWindow = UsageWindowSnapshot;

export type CodexCreditsBalance = CreditsBalanceSnapshot;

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

/** Values Rust sends in `ClaudeSwapHistoricalUsage.provenance` (`HISTORICAL_USAGE_PROVENANCE`). */
export type ClaudeSwapHistoricalProvenance = "source_reported_last_good";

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
