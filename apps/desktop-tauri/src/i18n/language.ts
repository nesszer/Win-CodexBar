import type { Language } from "../types/bridge";

// A record, so adding a `Language` variant fails to compile until it is listed here.
const LANGUAGES: Readonly<Record<Language, true>> = {
  english: true,
  chinese: true,
  chinesetraditional: true,
  japanese: true,
  korean: true,
  spanish: true,
  portuguesebrazil: true,
  russian: true,
  turkish: true,
  ukrainian: true,
  czech: true,
};

/** Narrows a language the bridge sends as a plain string to a known `Language`. */
export function isLanguage(value: string): value is Language {
  return Object.prototype.hasOwnProperty.call(LANGUAGES, value);
}
