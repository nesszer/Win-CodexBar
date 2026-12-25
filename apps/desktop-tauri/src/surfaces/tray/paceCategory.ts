import type { PaceSnapshot } from "../../types/bridge";

/**
 * Broad pace categories for the pace shown in the Settings usage details.
 *
 * The seven pace stages (`far_behind` to `far_ahead`) collapse into four
 * buckets with distinct colours.
 */
export type PaceCategory = "slow" | "steady" | "racing" | "burning";

export function paceCategory(stage: PaceSnapshot["stage"]): PaceCategory {
  switch (stage) {
    case "slightly_behind":
    case "behind":
    case "far_behind":
      return "slow";
    case "on_track":
      return "steady";
    case "slightly_ahead":
    case "ahead":
      return "racing";
    case "far_ahead":
      return "burning";
    default:
      return "steady";
  }
}
