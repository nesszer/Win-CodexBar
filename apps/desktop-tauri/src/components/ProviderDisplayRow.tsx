import { useLocale } from "../hooks/useLocale";
import type { LocaleKey } from "../i18n/keys";
import { localizeProviderText } from "../lib/providerText";
import { localizeProviderLabel } from "../lib/windowLabels";
import type { ProviderDisplayDetailSnapshot } from "../types/bridge";
import { BarChart } from "./charts/BarChart";

const MAX_ROWS_PER_SECTION = 24;

export interface ProviderDisplayDetailGroup {
  id: number;
  title: string | null;
  rows: ProviderDisplayDetailSnapshot[];
}

/** Group consecutive provider details and cap each rendered section. */
export function groupProviderDisplayDetails(
  details: ProviderDisplayDetailSnapshot[],
): ProviderDisplayDetailGroup[] {
  const groups: ProviderDisplayDetailGroup[] = [];
  for (const detail of details) {
    const title = detail.sectionTitle ?? null;
    const current = groups[groups.length - 1];
    if (
      current &&
      current.title === title &&
      current.rows.length < MAX_ROWS_PER_SECTION
    ) {
      current.rows.push(detail);
    } else {
      groups.push({ id: groups.length, title, rows: [detail] });
    }
  }
  return groups;
}

/** Request-unit formatter for provider detail charts (upstream #5667). */
export function formatRequestCount(value: number, t: (key: LocaleKey) => string): string {
  return value === 1
    ? t("ProviderTextOneRequest")
    : t("ProviderTextRequests").replace("{}", String(value));
}

/**
 * Optional bar chart carried by a display detail row (for example Ollama's
 * daily requests, upstream #5667). Renders nothing without chart points.
 */
export function ProviderDetailChart({
  detail,
  ariaLabel,
}: {
  detail: ProviderDisplayDetailSnapshot;
  ariaLabel: string;
}) {
  const { t } = useLocale();
  const points = detail.chart?.points ?? [];
  if (points.length === 0) return null;
  return (
    <div className="provider-detail-chart">
      <BarChart
        data={points.map((point) => ({ label: point.label, value: point.value }))}
        ariaLabel={ariaLabel}
        valueFormatter={(value) => formatRequestCount(value, t)}
      />
    </div>
  );
}

/**
 * One transient provider detail row for a `<dl>`: the title as `<dt>`, the
 * value [secondary] and an optional clamped progress bar as `<dd>`.
 *
 * Used by the settings provider detail (`UsageSection`) inside a
 * `provider-detail-grid`; the tray card renders the same data as key-value
 * rows in `card/DetailSections`.
 */
export function ProviderDisplayRow({
  detail,
  secondaryClassName,
  trackClassName,
  fillClassName,
}: {
  detail: ProviderDisplayDetailSnapshot;
  secondaryClassName?: string;
  trackClassName: string;
  fillClassName: string;
}) {
  const { t } = useLocale();
  const title = localizeProviderLabel(detail.title, t);
  const progress = detail.progress;
  const progressPercent =
    progress &&
    Number.isFinite(progress.used) &&
    Number.isFinite(progress.total) &&
    progress.total > 0
      ? Math.max(0, Math.min(100, (progress.used / progress.total) * 100))
      : null;

  return (
    <div style={{ display: "contents" }}>
      <dt>{title}</dt>
      <dd>
        {localizeProviderText(detail.value, t)}
        {detail.secondaryValue && secondaryClassName && (
          <>
            {" "}
            <span className={secondaryClassName}>
              {localizeProviderText(detail.secondaryValue, t)}
            </span>
          </>
        )}
        {progressPercent != null && (
          <div
            className={trackClassName}
            role="progressbar"
            aria-label={title}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={progressPercent}
          >
            <div className={fillClassName} style={{ width: `${progressPercent}%` }} />
          </div>
        )}
        <ProviderDetailChart detail={detail} ariaLabel={title} />
      </dd>
    </div>
  );
}
