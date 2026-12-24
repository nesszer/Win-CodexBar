import type { LocaleKey } from "../i18n/keys";

type Translate = (key: LocaleKey) => string;

/** "Unpriced 3" when that many requests had no known price, else null. */
export function unpricedRequestsNote(t: Translate, count: number | null | undefined): string | null {
  if (count == null || count <= 0) return null;
  return `${t("UsageSpendUnpricedCount")} ${count}`;
}
