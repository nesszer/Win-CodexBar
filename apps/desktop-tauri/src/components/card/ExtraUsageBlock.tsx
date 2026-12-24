import type {
  CostSnapshotBridge,
  CostSummaryDisplayStyle,
  RateWindowSnapshot,
} from "../../types/bridge";
import { useLocale } from "../../hooks/useLocale";
import { cardCostSection, convertingCostDisplay } from "../../lib/cardCost";
import { useCurrency } from "../../hooks/CurrencyProvider";
import { metricResetText } from "../../lib/metricRowModel";
import { useCountdownNow } from "./CardMetricRow";

/** The fields `metricResetText` reads; a cost reset has no quota data, so the rest is empty. */
function costResetWindow(resetsAt: string): RateWindowSnapshot {
  return {
    usedPercent: 0,
    remainingPercent: 100,
    windowMinutes: null,
    resetsAt,
    resetDescription: null,
    isExhausted: false,
    isInformational: false,
    descriptionIsDetail: false,
    reservePercent: null,
    reserveDescription: null,
    reserveWillLastToReset: false,
    reserveEtaSeconds: null,
    pace: null,
    monthlyLimitBlock: null,
  };
}

/**
 * Extra usage and cost block (upstream `MenuCardView+Costs.swift`): the title
 * in body-medium, the bar in the provider color, then the spend line on the
 * left and the percent on the right. A balance-only cost is one inline row.
 */
export default function ExtraUsageBlock({
  providerId,
  cost,
  style,
  resetTimeRelative,
  resetTimeShowBoth = false,
}: {
  providerId: string;
  cost: CostSnapshotBridge;
  style: CostSummaryDisplayStyle | undefined;
  resetTimeRelative: boolean;
  resetTimeShowBoth?: boolean;
}) {
  const { t } = useLocale();
  const currency = useCurrency();
  const section = cardCostSection(cost, style, t, providerId, currency);
  // The reset line uses the quota rows' wording (metricResetText) for the same resetsAt.
  const resetsAt = section && !section.inline && style !== "compact" ? cost.resetsAt : null;
  const now = useCountdownNow(Boolean(resetsAt));
  const resetText = resetsAt
    ? metricResetText(costResetWindow(resetsAt), resetTimeRelative, now, t, resetTimeShowBoth)
    : null;
  if (!section) return null;

  const converting = convertingCostDisplay(currency);
  const originalSpend = cost.currencySymbol
    ? `${cost.currencySymbol}${cost.used.toFixed(2)}`
    : cost.formattedUsed;
  const spendText = converting
    ? converting.format(cost.used, cost.currencyCode, cost.currencySymbol)
    : originalSpend;
  const monthlySpend =
    providerId === "mistral" ? `${t("MistralMonthlySpend")}: ${spendText}` : null;

  if (section.inline) {
    return (
      <section className="card-extra card-extra--inline">
        <div className="card-extra__line">
          <span className="card-extra__title">{section.title}</span>
          <span className="card-extra__inline-value">{section.spendLine}</span>
        </div>
        {monthlySpend && <span className="card-extra__caption">{monthlySpend}</span>}
      </section>
    );
  }

  return (
    <section className="card-extra">
      <span className="card-extra__title">{section.title}</span>
      {section.percentUsed != null && (
        <div
          className="card-extra__track"
          role="progressbar"
          aria-label={section.title}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={section.percentUsed}
        >
          <div className="card-extra__fill" style={{ width: `${section.percentUsed}%` }} />
        </div>
      )}
      <div className="card-extra__line">
        <span className="card-extra__spend">{section.spendLine}</span>
        {section.percentLine && (
          <span className="card-extra__caption">{section.percentLine}</span>
        )}
      </div>
      {section.balanceLine && <span className="card-extra__caption">{section.balanceLine}</span>}
      {resetText && <span className="card-extra__caption">{resetText}</span>}
      {monthlySpend && <span className="card-extra__caption">{monthlySpend}</span>}
    </section>
  );
}
