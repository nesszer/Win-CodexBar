import { useLocale } from "../hooks/useLocale";
import { useNow } from "../hooks/useNow";
import { type MinimalOverviewOptions, minimalOverviewRows } from "../lib/minimalOverview";
import type { OverviewEntry } from "../lib/overviewAccountRows";

interface MinimalOverviewProps extends Omit<MinimalOverviewOptions, "now"> {
  entries: readonly OverviewEntry[];
  onSelect: (providerId: string) => void;
}

/** Overview layout "Minimal": one line per provider, soonest reset first. */
export default function MinimalOverview({ entries, onSelect, ...options }: MinimalOverviewProps) {
  const { t } = useLocale();
  const now = useNow();
  return (
    <ul className="minimal-overview">
      {minimalOverviewRows(entries, { ...options, now }, t).map((row) => (
        <li key={row.key}>
          <button
            type="button"
            className="minimal-overview__row"
            title={row.description}
            aria-label={row.description}
            onClick={() => onSelect(row.providerId)}
          >
            <span className="minimal-overview__name">{row.name}</span>
            <span className="minimal-overview__value">{row.value}</span>
            <span className="minimal-overview__reset">{row.reset}</span>
            <span className="minimal-overview__dot" data-reset={row.proximity} />
          </button>
        </li>
      ))}
    </ul>
  );
}
