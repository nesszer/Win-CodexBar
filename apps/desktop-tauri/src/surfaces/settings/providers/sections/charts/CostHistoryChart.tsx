import { BarChart } from "../../../../../components/charts/BarChart";
import { providerCostColor } from "../../../../../components/charts/chartPalette";
import { incompleteRequestsTooltip } from "../../../../../lib/incompleteRequests";
import { unpricedRequestsNote } from "../../../../../lib/unpricedRequests";
import type { LocaleKey } from "../../../../../i18n/keys";
import type { DailyCostPoint } from "../../../../../types/bridge";

interface Props {
  data: DailyCostPoint[];
  title: string;
  ariaLabel: string;
  providerId: string;
  animations: boolean;
  emptyMessage: string;
  /** The local history behind these costs is not complete. */
  incomplete: boolean;
  t: (key: LocaleKey) => string;
}

/**
 * Port target: the cost_history bar cluster in
 * `rust/src/native_ui/preferences.rs::render_provider_detail_panel`.
 * Phase 10 wires through per-provider palette tokens + animation flags.
 */
export function CostHistoryChart({
  data,
  title,
  ariaLabel,
  providerId,
  animations,
  emptyMessage,
  incomplete,
  t,
}: Props) {
  const recent = data.slice(-30);
  const points = recent.map((p) => ({
    label: p.date,
    value: p.value,
    incompleteNote:
      [
        incompleteRequestsTooltip(t, p.incompleteRequestCount),
        unpricedRequestsNote(t, p.unpricedRequestCount),
      ]
        .filter(Boolean)
        .join(" \u00b7 ") || undefined,
  }));
  // A day with only unpriced requests has no bar to hover, so the total sits
  // in the title.
  const unpriced = unpricedRequestsNote(
    t,
    recent.reduce((sum, p) => sum + (p.unpricedRequestCount ?? 0), 0),
  );
  const partialNote =
    incomplete || unpriced
      ? [t("PanelPartialEstimate"), unpriced].filter(Boolean).join(" \u00b7 ")
      : null;
  return (
    <div className="provider-detail-chart">
      <div className="provider-detail-chart__title">
        {title}
        {partialNote && (
          <span className="provider-detail-chart__refreshing">{partialNote}</span>
        )}
      </div>
      <BarChart
        data={points}
        color={providerCostColor(providerId)}
        ariaLabel={ariaLabel}
        valueFormatter={(v) => `$${v.toFixed(2)}`}
        animations={animations}
        emptyMessage={emptyMessage}
      />
    </div>
  );
}
