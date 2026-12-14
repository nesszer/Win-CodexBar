import type { ClaudeSwapHistoricalProvenance } from "../types/bridge";

const PROVENANCES: Record<ClaudeSwapHistoricalProvenance, true> = {
  source_reported_last_good: true,
};

/** True when a claude-swap historical usage record carries a provenance Rust defines. */
export function isClaudeSwapHistoricalProvenance(
  value: string,
): value is ClaudeSwapHistoricalProvenance {
  return Object.prototype.hasOwnProperty.call(PROVENANCES, value);
}
