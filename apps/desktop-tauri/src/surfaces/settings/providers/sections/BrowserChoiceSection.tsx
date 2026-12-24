import { useCallback, useEffect, useRef, useState } from "react";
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
  /** Changes with every detail reload, for example after a cookie is saved. */
  revision?: unknown;
  t: (key: LocaleKey) => string;
  onChanged: () => void;
}

/**
 * Per-provider browser picker for automatic cookie imports.
 *
 * The backend offers options only while a fetch would read a browser and there
 * is something to choose (or a saved browser is missing from this machine).
 */
export function BrowserChoiceSection({
  providerId,
  cookieSource,
  usageSource,
  revision,
  t,
  onChanged,
}: Props) {
  const [choice, setChoice] = useState<ProviderBrowserChoice | null>(null);
  const [busy, setBusy] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  // Only the newest load may change the picker: an older one can finish later.
  const latestLoad = useRef(0);

  const load = useCallback(async () => {
    const request = ++latestLoad.current;
    try {
      const next = await getProviderBrowserChoice(providerId);
      if (request !== latestLoad.current) return;
      setChoice(next);
      setLoadError(null);
    } catch (e) {
      if (request !== latestLoad.current) return;
      setLoadError(String(e));
    }
  }, [providerId]);

  useEffect(() => {
    setChoice(null);
    setLoadError(null);
    setSaveError(null);
  }, [providerId, cookieSource, usageSource]);

  useEffect(() => {
    void load();
  }, [load, cookieSource, usageSource, revision]);

  const handleChange = async (value: string) => {
    if (busy || !choice || value === choice.selected) return;
    setBusy(true);
    setSaveError(null);
    try {
      await setProviderBrowser(providerId, value);
      await load();
      onChanged();
    } catch (e) {
      setSaveError(String(e));
    } finally {
      setBusy(false);
    }
  };

  const error = saveError ?? loadError;
  const hasOptions = choice !== null && choice.options.length > 0;
  if (!hasOptions && error) {
    return (
      <section className="provider-detail-section">
        <h4>{t("ProviderCookieBrowser")}</h4>
        <p className="provider-detail-error" role="alert">
          {error}
        </p>
        <button
          type="button"
          className="credential-btn credential-btn--secondary"
          onClick={() => {
            setSaveError(null);
            void load();
          }}
        >
          {t("BannerRetry")}
        </button>
      </section>
    );
  }
  if (!hasOptions) return null;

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
