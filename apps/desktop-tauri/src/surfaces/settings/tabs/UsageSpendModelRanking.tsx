import { useState } from "react";
import type { LocaleKey } from "../../../i18n/keys";
import type { SpendModelCurrencyGroup, SpendModelRankingRow } from "../../../types/bridge";
import { formatUsd } from "../../../lib/usageSpendSharing";
import { formatCompactTokens } from "../../../lib/usageSpendDashboard";

type Translate = (key: LocaleKey) => string;

/** Share of the whole group, as percent. Shares under 1% keep one decimal. */
export function spendModelShareText(share: number): string {
  const digits = share > 0 && share < 0.01 ? 1 : 0;
  return new Intl.NumberFormat(undefined, {
    style: "percent",
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  }).format(share);
}

function valueText(
  row: SpendModelRankingRow,
  currency: string,
  basis: SpendModelCurrencyGroup["basis"],
  tokenLabel: string,
): string {
  if (basis !== "tokens" && row.costUsd != null) return formatUsd(row.costUsd, currency);
  if (row.totalTokens == null) return "—";
  const tokens = formatCompactTokens(row.totalTokens);
  return basis === "tokens" ? tokens : `${tokens} ${tokenLabel}`;
}

/**
 * One currency group of the cross-provider Models view. Ranking, shares and
 * the collapsed row count come from Rust; this component only draws them.
 */
export function UsageSpendModelRanking({ group, t }: { group: SpendModelCurrencyGroup; t: Translate }) {
  const [showsAll, setShowsAll] = useState(false);
  const total = group.rows.length;
  const visible = showsAll ? total : Math.min(total, group.collapsedRowCount);
  const canExpand = group.collapsedRowCount < total;

  return (
    <div className="usage-spend-models">
      {(group.partial || group.basis) && (
        <p className="settings-section__caption">
          {group.partial && <span>{t("UsageSpendPartialModelBreakdown")} </span>}
          {group.basis === "cost" && <span>{t("UsageSpendEstimatedSpend")}</span>}
          {group.basis === "tokens" && <span>{t("UsageSpendTrackedTokens")}</span>}
        </p>
      )}
      <ol className="usage-spend-models__list">
        {group.rows.slice(0, visible).map((row, index) => (
          <li key={`${row.providerId}:${row.model}:${index}`} className="usage-spend-models__row">
            <div className="usage-spend-models__name">
              <span className="usage-spend-models__model" title={row.model}>{row.model}</span>
              <span className="settings-section__caption">{row.providerName}</span>
            </div>
            {row.share != null && <span className="usage-spend-models__share">{spendModelShareText(row.share)}</span>}
            <span className="usage-spend-models__value">
              {valueText(row, group.currency, group.basis, t("UsageSpendTokens"))}
            </span>
            {row.share != null && <progress className="usage-spend-models__bar" value={row.share} max={1} aria-hidden="true" />}
          </li>
        ))}
      </ol>
      {canExpand && (
        <button
          type="button"
          className="credential-btn credential-btn--secondary"
          style={{ justifySelf: "start" }}
          aria-expanded={showsAll}
          onClick={() => setShowsAll((value) => !value)}
        >
          {showsAll ? t("UsageSpendShowLess") : `${t("UsageSpendShowAll")} (${total})`}
        </button>
      )}
    </div>
  );
}
