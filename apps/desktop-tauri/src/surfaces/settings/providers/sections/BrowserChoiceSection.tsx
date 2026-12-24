import { useCallback, useEffect, useState } from "react";
import type { ProviderBrowserChoice } from "../../../../types/bridge";
import type { LocaleKey } from "../../../../i18n/keys";
import {
  getProviderBrowserChoice,
  setProviderBrowser,
} from "../../../../lib/tauri";

interface Props {
  providerId: string;
  cookieSource: string | null;
  usageSource: string | null;
  t: (key: LocaleKey) => string;
  onChanged: () => void;
}

/**
 * Per-provider browser picker for automatic cookie imports.
 *
 * Shown only when the cookie source is Automatic and the provider offers more
 * than one choice (or a saved browser is missing from this machine).
 */
export function BrowserChoiceSection({
  providerId,
  cookieSource,
  usageSource,
  t,
  onChanged,
}: Props) {
  const [choice, setChoice] = useState<ProviderBrowserChoice | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(
    async (signal?: { stale: boolean }) => {
      try {
        const next = await getProviderBrowserChoice(providerId);
        if (signal?.stale) return;
        setChoice(next);
      } catch (e) {
        if (signal?.stale) return;
        setError(String(e));
      }
    },
    [providerId],
  );

  useEffect(() => {
    const signal = { stale: false };
    setChoice(null);
    setError(null);
    void load(signal);
    return () => {
      signal.stale = true;
    };
  }, [load, cookieSource, usageSource]);

  const handleChange = async (value: string) => {
    if (busy || !choice || value === choice.selected) return;
    setBusy(true);
    setError(null);
    try {
      await setProviderBrowser(providerId, value);
      const next = await getProviderBrowserChoice(providerId);
      setChoice(next);
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  if (
    (cookieSource !== null && cookieSource !== "auto") ||
    !choice ||
    choice.options.length === 0
  ) {
    return null;
  }

  return (
    <section className="provider-detail-section">
      <h4>{t("ProviderCookieBrowser")}</h4>
      <select
        className="select"
        aria-label={t("ProviderCookieBrowser")}
        value={choice.selected}
        disabled={busy}
        onChange={(e) => void handleChange(e.target.value)}
      >
        {choice.options.map((option) => (
          <option key={option.value} value={option.value}>
            {option.label}
          </option>
        ))}
      </select>
      {error && <p className="provider-detail-error">{error}</p>}
    </section>
  );
}
