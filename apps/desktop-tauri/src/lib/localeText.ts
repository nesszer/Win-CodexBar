import type { LocaleKey } from "../i18n/keys";

/** Fills each "{}" in a locale string, in order. */
export function fill(template: string, ...values: Array<string | number>): string {
  return values.reduce<string>((text, value) => text.replace("{}", String(value)), template);
}

export function intlLocale(t: (key: LocaleKey) => string): string | undefined {
  const locale = t("IntlLocale");
  return /^[a-z]{2}-[A-Z]{2}$/.test(locale) ? locale : undefined;
}
