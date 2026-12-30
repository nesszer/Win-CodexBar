import { useCallback, useEffect, useRef, useState } from "react";
import {
  cancelCookieSignIn,
  getCookieSignInState,
  getManualCookies,
  importBrowserCookies,
  listDetectedBrowsers,
  removeManualCookie,
  setManualCookie,
  startCookieSignIn,
} from "../../../lib/tauri";
import { Select } from "../../../components/FormControls";
import { useLocale } from "../../../hooks/useLocale";
import { useTauriEvent } from "../../../hooks/useTauriEvent";
import { EVENTS } from "../../../types/generated/bridgeNames";
import type {
  CookieInfoBridge,
  CookieSignInOutcome,
  CookieSignInStatePayload,
  DetectedBrowserBridge,
} from "../../../types/bridge";

interface Props {
  providerId: string;
  cookieDomain: string | null;
  /** Offers the private sign-in window above import and paste. */
  signInSupported: boolean;
  /** Called after the stored cookie changes so the detail pane can refresh. */
  onChanged?: () => void;
}

function cookiePlaceholder(
  providerId: string,
  t: ReturnType<typeof useLocale>["t"],
): string {
  if (providerId === "ollama") {
    return t("BrowserCookiePlaceholderOllama");
  }
  if (providerId === "t3chat") {
    return t("BrowserCookiePlaceholderCurl");
  }
  return t("BrowserCookiePlaceholderDefault");
}

/**
 * Per-provider browser cookie management. Renders nothing for providers
 * that do not have a cookieDomain (i.e. don't authenticate via web cookies).
 */
export function CookieSection({
  providerId,
  cookieDomain,
  signInSupported,
  onChanged,
}: Props) {
  const { t } = useLocale();
  const [saved, setSaved] = useState<CookieInfoBridge | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [browsers, setBrowsers] = useState<DetectedBrowserBridge[]>([]);
  const [browsersLoaded, setBrowsersLoaded] = useState(false);
  const [browserType, setBrowserType] = useState("");
  const [importStatus, setImportStatus] = useState<string | null>(null);
  const [importError, setImportError] = useState<string | null>(null);

  const [activeSignInProvider, setActiveSignInProvider] = useState<string | null>(null);
  const [signInStatus, setSignInStatus] = useState<string | null>(null);
  const [signInError, setSignInError] = useState<string | null>(null);

  const [pasteValue, setPasteValue] = useState("");

  const mountedRef = useRef(true);
  const ownsInFlightRef = useRef(false);
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const signingIn = activeSignInProvider === providerId;
  const otherSigningIn =
    activeSignInProvider !== null && activeSignInProvider !== providerId;
  const controlsBusy = busy || signingIn;

  const reload = useCallback(async (signal: { stale: boolean }) => {
    try {
      const cookies = await getManualCookies();
      if (signal.stale) return;
      setSaved(cookies.find((c) => c.providerId === providerId) ?? null);
    } catch (err: unknown) {
      if (signal.stale) return;
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      if (!signal.stale) setLoaded(true);
    }
  }, [providerId]);

  useEffect(() => {
    if (cookieDomain === null) return;
    const signal = { stale: false };
    setLoaded(false);
    setError(null);
    setImportError(null);
    setImportStatus(null);
    setSignInError(null);
    setSignInStatus(null);
    setPasteValue("");
    setSaved(null);
    void reload(signal);
    return () => { signal.stale = true; };
  }, [reload, cookieDomain]);

  useEffect(() => {
    if (cookieDomain === null || !signInSupported) {
      setActiveSignInProvider(null);
      return;
    }
    let stale = false;
    void getCookieSignInState()
      .then((active) => {
        if (!stale) setActiveSignInProvider(active);
      })
      .catch(() => {
        // A failed lookup leaves the button usable; starting sign-in reports any real error.
      });
    return () => {
      stale = true;
    };
  }, [cookieDomain, providerId, signInSupported]);

  const applySignInOutcome = useCallback(
    async (outcome: CookieSignInOutcome) => {
      if (outcome === "saved") {
        try {
          const next = await getManualCookies();
          if (!mountedRef.current) return;
          setSaved(next.find((c) => c.providerId === providerId) ?? null);
        } catch {
          // The cookie is already saved; keep the status banner and let onChanged refresh.
        }
        if (!mountedRef.current) return;
        setSignInStatus(t("CookieSignInSaved"));
        onChanged?.();
      } else if (outcome === "timed-out") {
        setSignInError(t("CookieSignInTimedOut"));
      }
    },
    [onChanged, providerId, t],
  );

  useTauriEvent<CookieSignInStatePayload>(
    EVENTS.COOKIE_SIGN_IN_CHANGED,
    ({ payload }) => {
      if (!signInSupported) return;
      setActiveSignInProvider(payload.activeProviderId ?? null);
      if (
        payload.finishedProviderId === providerId &&
        !ownsInFlightRef.current
      ) {
        if (payload.error) {
          setSignInStatus(null);
          setSignInError(payload.error);
        } else if (payload.outcome) {
          setSignInError(null);
          void applySignInOutcome(payload.outcome);
        }
      }
    },
    [signInSupported, providerId, applySignInOutcome],
  );

  useEffect(() => {
    if (cookieDomain === null) return;
    listDetectedBrowsers(providerId)
      .then((list) => {
        setBrowsers(list);
        setBrowsersLoaded(true);
        if (list.length > 0) setBrowserType(list[0].browserType);
      })
      .catch(() => {
        // A failed lookup says nothing about installed browsers, so the
        // empty-state hint stays hidden.
      });
  }, [cookieDomain, providerId]);

  if (cookieDomain === null) return null;
  if (!loaded) return null;

  const handleRemove = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await removeManualCookie(providerId);
      setSaved(next.find((c) => c.providerId === providerId) ?? null);
      onChanged?.();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleImport = async () => {
    if (!browserType) return;
    setBusy(true);
    setImportError(null);
    setImportStatus(null);
    try {
      const next = await importBrowserCookies(providerId, browserType);
      setSaved(next.find((c) => c.providerId === providerId) ?? null);
      setImportStatus(t("BrowserCookieImportSuccess"));
      onChanged?.();
    } catch (err: unknown) {
      setImportError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleSignIn = async () => {
    setBusy(true);
    setActiveSignInProvider(providerId);
    ownsInFlightRef.current = true;
    setSignInError(null);
    setSignInStatus(null);
    try {
      const outcome = await startCookieSignIn(providerId);
      if (!mountedRef.current) return;
      await applySignInOutcome(outcome);
    } catch (err: unknown) {
      if (!mountedRef.current) return;
      setSignInError(err instanceof Error ? err.message : String(err));
    } finally {
      ownsInFlightRef.current = false;
      if (mountedRef.current) {
        setActiveSignInProvider((current) =>
          current === providerId ? null : current,
        );
        setBusy(false);
      }
    }
  };

  const handleCancelSignIn = async () => {
    try {
      await cancelCookieSignIn();
    } catch (err: unknown) {
      setSignInError(err instanceof Error ? err.message : String(err));
    }
  };

  const handlePaste = async () => {
    if (!pasteValue.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await setManualCookie(providerId, pasteValue.trim());
      setSaved(next.find((c) => c.providerId === providerId) ?? null);
      setPasteValue("");
      onChanged?.();
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="provider-detail-section">
      <h4>{t("BrowserCookiesSectionTitle")}</h4>

      {error && (
        <div className="settings-status settings-status--error">{error}</div>
      )}

      {saved ? (
        <ul className="credential-list">
          <li className="credential-card">
            <div className="credential-card__header">
              <div className="credential-card__info">
                <span className="credential-card__meta">
                  <span className="credential-card__badge credential-card__badge--set">
                    {t("BrowserCookieSavedBadge")}
                  </span>
                  <span className="credential-card__date">{saved.savedAt}</span>
                </span>
              </div>
              <div className="credential-card__actions">
                <button
                  type="button"
                  className="credential-btn credential-btn--danger"
                  disabled={controlsBusy}
                  onClick={() => void handleRemove()}
                >
                  {t("BrowserCookieRemove")}
                </button>
              </div>
            </div>
          </li>
        </ul>
      ) : (
        <p className="credential-empty">{t("BrowserCookieNoneSaved")}</p>
      )}

      {signInSupported && (
        <>
          {signInError && (
            <div className="settings-status settings-status--error">
              {signInError}
            </div>
          )}
          {signInStatus && (
            <div className="settings-status settings-status--ok">
              {signInStatus}
            </div>
          )}
          <p className="credential-empty">
            {signingIn ? t("CookieSignInWaiting") : t("CookieSignInHelper")}
          </p>
          <div className="credential-add-form">
            {signingIn ? (
              <button
                type="button"
                className="credential-btn"
                onClick={() => void handleCancelSignIn()}
              >
                {t("CookieSignInCancel")}
              </button>
            ) : (
              <button
                type="button"
                className="credential-btn credential-btn--primary"
                disabled={controlsBusy || otherSigningIn}
                onClick={() => void handleSignIn()}
              >
                {t("CookieSignInButton")}
              </button>
            )}
          </div>
        </>
      )}

      {browsersLoaded && browsers.length === 0 && (
        <p className="credential-empty">{t("NoBrowsersDetectedHint")}</p>
      )}

      {browsersLoaded && browsers.length > 0 && (
        <>
          {importError && (
            <div className="settings-status settings-status--error">
              {importError}
            </div>
          )}
          {importStatus && (
            <div className="settings-status settings-status--ok">
              {importStatus}
            </div>
          )}
          <div className="credential-add-form">
            <Select
              value={browserType}
              options={browsers.map((b) => ({
                value: b.browserType,
                label: `${b.displayName} (${b.profileCount} ${
                  b.profileCount === 1
                    ? t("BrowserCookieProfileSingular")
                    : t("BrowserCookieProfilePlural")
                })`,
              }))}
              onChange={setBrowserType}
              disabled={controlsBusy}
            />
            <button
              type="button"
              className="credential-btn credential-btn--primary"
              disabled={controlsBusy || !browserType}
              onClick={() => void handleImport()}
            >
              {t("BrowserCookieImportFromBrowser")}
            </button>
          </div>
        </>
      )}

      <div className="credential-add-form">
        <textarea
          className="text-input credential-textarea"
          placeholder={cookiePlaceholder(providerId, t)}
          rows={3}
          value={pasteValue}
          onChange={(e) => setPasteValue(e.target.value)}
          disabled={controlsBusy}
        />
        <button
          type="button"
          className="credential-btn credential-btn--primary"
          disabled={controlsBusy || !pasteValue.trim()}
          onClick={() => void handlePaste()}
        >
          {t("BrowserCookieSave")}
        </button>
      </div>
    </section>
  );
}
