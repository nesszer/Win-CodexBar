import { useCallback, useEffect, useRef, useState } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  getApiKeyProviders,
  getApiKeys,
  openProviderDashboard,
  removeApiKey,
  setApiKey,
} from "../../../lib/tauri";
import { useLocale } from "../../../hooks/useLocale";
import type {
  ApiKeyInfoBridge,
  ApiKeyProviderInfoBridge,
} from "../../../types/bridge";
import { EVENTS } from "../../../types/generated/bridgeNames";

interface Props {
  providerId: string;
}

/**
 * Per-provider API key management, embedded inside the ProviderDetailPane.
 * Mirrors the upstream macOS layout where credential management lives next
 * to provider state instead of in a separate tab.
 */
export function ApiKeySection({ providerId }: Props) {
  const { t } = useLocale();
  const [info, setInfo] = useState<ApiKeyProviderInfoBridge | null>(null);
  const [saved, setSaved] = useState<ApiKeyInfoBridge | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [editing, setEditing] = useState(false);
  const [editValue, setEditValue] = useState("");
  const [editLabel, setEditLabel] = useState("");

  // Shared by the mount and refresh effects: reloads can overlap and finish
  // out of order, and only the newest one may write state.
  const reloadGeneration = useRef(0);

  const reload = useCallback(async (signal: { stale: boolean }) => {
    const generation = ++reloadGeneration.current;
    const isCurrent = () =>
      !signal.stale && generation === reloadGeneration.current;
    try {
      const [providers, keys] = await Promise.all([
        getApiKeyProviders(),
        getApiKeys(),
      ]);
      if (!isCurrent()) return;
      setInfo(providers.find((p) => p.id === providerId) ?? null);
      setSaved(keys.find((k) => k.providerId === providerId) ?? null);
    } catch (err: unknown) {
      if (!isCurrent()) return;
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      if (isCurrent()) setLoaded(true);
    }
  }, [providerId]);

  useEffect(() => {
    const signal = { stale: false };
    setLoaded(false);
    setEditing(false);
    setEditValue("");
    setEditLabel("");
    setError(null);
    setInfo(null);
    setSaved(null);
    void reload(signal);
    return () => { signal.stale = true; };
  }, [reload]);

  // Keys can change outside this section: another window saves through the
  // bridge (`api-keys-updated`), or a CLI write lands in the keys file, which
  // can't emit. Re-read on both events and on window focus. Unlike the mount
  // effect above, this leaves an open edit form and its draft untouched.
  useEffect(() => {
    const signal = { stale: false };
    const refresh = () => void reload(signal);
    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") refresh();
    };
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", onVisibilityChange);
    let active = true;
    let unlisten: UnlistenFn | undefined;
    // `Promise.resolve` tolerates test mocks that return a bare unlisten fn.
    Promise.resolve(listen(EVENTS.API_KEYS_UPDATED, refresh))
      .then((fn) => {
        if (active) unlisten = fn;
        else fn?.();
      })
      .catch(() => {});
    return () => {
      signal.stale = true;
      active = false;
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      unlisten?.();
    };
  }, [reload]);

  if (!loaded) return null;
  // Provider doesn't support API keys — render nothing.
  // Distinguish from "failed to load" by checking error state.
  if (!info && !error) return null;
  if (!info && error) {
    return (
      <section className="provider-detail-section">
        <h4>{t("ApiKeyTitle")}</h4>
        <div className="settings-status settings-status--error">{error}</div>
      </section>
    );
  }
  // After the guards above, info is guaranteed non-null.
  if (!info) return null;

  const handleSave = async () => {
    if (!editValue.trim()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await setApiKey(
        providerId,
        editValue.trim(),
        editLabel.trim() || undefined,
      );
      setSaved(next.find((k) => k.providerId === providerId) ?? null);
      setEditing(false);
      setEditValue("");
      setEditLabel("");
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleRemove = async () => {
    setBusy(true);
    setError(null);
    try {
      const next = await removeApiKey(providerId);
      setSaved(next.find((k) => k.providerId === providerId) ?? null);
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="provider-detail-section">
      <h4>{t("ApiKeyTitle")}</h4>

      {error && (
        <div className="settings-status settings-status--error">{error}</div>
      )}

      <ul className="credential-list">
        <li className="credential-card">
          <div className="credential-card__header">
            <div className="credential-card__info">
              <span className="credential-card__meta">
                {saved ? (
                  <>
                    <span className="credential-card__badge credential-card__badge--set">
                      {t("KeySet")}
                    </span>
                    <span className="credential-card__masked">
                      {saved.maskedKey}
                    </span>
                    {saved.label && (
                      <span className="credential-card__label">
                        {saved.label}
                      </span>
                    )}
                    <span className="credential-card__date">
                      {t("LastUpdated")} {saved.savedAt}
                    </span>
                  </>
                ) : (
                  <span className="credential-card__badge credential-card__badge--unset">
                    {t("ApiKeyNotSet")}
                  </span>
                )}
              </span>
            </div>
            <div className="credential-card__actions">
              {!editing && (
                <button
                  type="button"
                  className="credential-btn"
                  disabled={busy}
                  onClick={() => {
                    setEditing(true);
                    setEditValue("");
                    setEditLabel(saved?.label ?? "");
                  }}
                >
                  {saved ? t("ApiKeyUpdate") : t("AddKey")}
                </button>
              )}
              {saved && !editing && (
                <button
                  type="button"
                  className="credential-btn credential-btn--danger"
                  disabled={busy}
                  onClick={() => void handleRemove()}
                >
                  {t("Remove")}
                </button>
              )}
            </div>
          </div>

          {info.help && !editing && (
            <p className="credential-card__help">{info.help}</p>
          )}

          {info.dashboardUrl && !editing && (
            <button
              type="button"
              className="credential-card__link"
              onClick={() =>
                void openProviderDashboard(providerId).catch((err: unknown) =>
                  setError(err instanceof Error ? err.message : String(err)),
                )
              }
            >
              {t("OpenProviderDashboard").replace("{}", info.displayName)} ↗
            </button>
          )}

          {editing && (
            <div className="credential-card__edit">
              <input
                type="password"
                className="text-input credential-card__input"
                placeholder={t("PasteApiKeyHere")}
                autoComplete="off"
                value={editValue}
                onChange={(e) => setEditValue(e.target.value)}
                disabled={busy}
              />
              <input
                type="text"
                className="text-input credential-card__input credential-card__input--label"
                placeholder={t("ApiKeyLabelOptional")}
                value={editLabel}
                onChange={(e) => setEditLabel(e.target.value)}
                disabled={busy}
              />
              <div className="credential-card__edit-actions">
                <button
                  type="button"
                  className="credential-btn credential-btn--primary"
                  disabled={busy || !editValue.trim()}
                  onClick={() => void handleSave()}
                >
                  {t("Save")}
                </button>
                <button
                  type="button"
                  className="credential-btn"
                  disabled={busy}
                  onClick={() => {
                    setEditing(false);
                    setEditValue("");
                    setEditLabel("");
                  }}
                >
                  {t("Cancel")}
                </button>
              </div>
            </div>
          )}
        </li>
      </ul>
    </section>
  );
}
