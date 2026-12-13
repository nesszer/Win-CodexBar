import type {
  CostSummaryDisplayStyle,
  ProviderChartData,
  ProviderThroughputSnapshot,
  ProviderUsageSnapshot,
} from "../../types/bridge";
import { formatCostAmount } from "../../lib/cardCost";
import type { CardConversations } from "../../lib/cardConversations";
import type { MetricEntry } from "./CardMetricRow";
import { isProviderPlaceholder } from "../../lib/trayProviders";

export interface MenuCardPresence {
  hasMetrics: boolean;
  /** Inventory rows or provider key-value details. */
  hasDetailSections: boolean;
  /**
   * The compact Overview draws the full card: no row other than a synthetic
   * placeholder (upstream #4332 `usesFullCard`: `compact && metrics.isEmpty`,
   * where a placeholder primary is not a metric).
   */
  usesFullCard: boolean;
  /** Draw the detail sections: on the full card, or when `usesFullCard`. */
  showsDetailSections: boolean;
  hasCost: boolean;
  /** Draw the cost block: on the full card, or when `usesFullCard`. */
  showsCost: boolean;
  localUsage: ProviderChartData["localUsage"] | null;
  wayfinderUsage: ProviderUsageSnapshot["wayfinderUsage"] | null;
  /** Last-hour Tokens/min grid (OpenAI API Live Usage); full card only. */
  openAiThroughput: ProviderThroughputSnapshot | null;
  /** Local conversations list; full card only. */
  conversations: CardConversations | null;
  hasDetails: boolean;
  /**
   * Plan renewal / expiry line under the quota rows. The compact Overview
   * drops it unless `usesFullCard` (upstream 0.75.0 #4484).
   */
  planDateNote: string | null;
}

/**
 * A cost that carries only a balance (no cap, not a spend summary) adds
 * nothing when a provider detail row already shows that balance. Upstream
 * has no cost block for such providers, so the card keeps the detail row.
 */
function balanceRepeatsDetail(provider: ProviderUsageSnapshot): boolean {
  const cost = provider.cost;
  // A provider that styles its cost block (upstream `ProviderCostMenuCardStyle`,
  // such as LithosAI's "Credits") keeps it beside the matching detail row.
  if (cost?.titleKey) return false;
  if (!cost || cost.balance == null || (cost.limit ?? 0) > 0 || cost.alwaysVisible) {
    return false;
  }
  const balance = cost.formattedBalance || formatCostAmount(cost.balance, cost.currencyCode);
  return (provider.displayDetails ?? []).some((detail) => detail.value.trim() === balance);
}

/**
 * Which card sections exist. A card with an error or a loading placeholder, or whose only content the
 * compact Overview drops, renders its header alone with no divider.
 */
export function describeCard(
  provider: ProviderUsageSnapshot,
  chartData: ProviderChartData | null,
  visibleMetrics: MetricEntry[],
  costSummaryDisplayStyle: CostSummaryDisplayStyle = "detailed",
  compactOverview = false,
  planNote: string | null = null,
  conversationList: CardConversations | null = null,
): MenuCardPresence {
  // A loading placeholder hides its details like an error does, but draws no error line.
  const hidesDetails = !!provider.error || isProviderPlaceholder(provider);
  const hasMetrics = !hidesDetails && visibleMetrics.length > 0;
  const hasCost =
    !hidesDetails &&
    !!provider.cost &&
    (costSummaryDisplayStyle !== "hidden" || provider.cost.alwaysVisible) &&
    !balanceRepeatsDetail(provider);
  const hasDetailSections =
    !hidesDetails &&
    ((provider.inventory?.length ?? 0) > 0 || (provider.displayDetails?.length ?? 0) > 0);
  const hasMeasuredMetrics = hasMetrics && visibleMetrics.some((metric) => !metric.snap.isPlaceholder);
  const usesFullCard = compactOverview && !hasMeasuredMetrics;
  const fullSections = !compactOverview || usesFullCard;
  const showsDetailSections = hasDetailSections && fullSections;
  const showsCost = hasCost && fullSections;
  const localUsage = hidesDetails ? null : chartData?.localUsage ?? null;
  const wayfinderUsage =
    !hidesDetails && provider.providerId === "wayfinder" ? provider.wayfinderUsage : null;
  const planDateNote = !hidesDetails && planNote && fullSections ? planNote : null;
  // The Tokens/min grid is a full-card section; the compact Overview leaves it out.
  const openAiThroughput =
    !hidesDetails && !compactOverview && provider.providerId === "openaiapi"
      ? provider.throughput ?? null
      : null;
  const conversations = !hidesDetails && !compactOverview ? conversationList : null;
  const hasDetails = compactOverview
    ? hasMetrics || showsDetailSections || showsCost || !!wayfinderUsage || !!planDateNote
    : hasMetrics ||
      hasDetailSections ||
      hasCost ||
      !!localUsage ||
      !!wayfinderUsage ||
      !!openAiThroughput ||
      !!conversations ||
      !!planDateNote;
  return {
    hasMetrics,
    usesFullCard,
    hasDetailSections,
    showsDetailSections,
    hasCost,
    showsCost,
    localUsage,
    wayfinderUsage,
    openAiThroughput,
    conversations,
    hasDetails,
    planDateNote,
  };
}
