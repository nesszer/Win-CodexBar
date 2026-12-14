import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { ClaudeAccount, ClaudeSwapAccountSource } from "../../../../../types/bridge";
import type { ClaudeReconciliationSnapshot } from "../../../../../types/bridge";
import type { Language } from "../../../../../types/bridge";
import type { LocaleKey } from "../../../../../i18n/keys";
import {
  claudeAccountsList,
  claudeAccountAdd,
  claudeAccountReauthenticate,
  claudeAccountCancelLogin,
  claudeAccountSaveCurrent,
  claudeAccountRemove,
  claudeAccountSwitch,
} from "../../../../../lib/tauri";
import { ClaudeSwapAccountsSection } from "./ClaudeSwapAccountsSection";
import ClaudeAccountUsage from "../../../../../components/ClaudeAccountUsage";
import {
  buildAccountOrdinals,
  buildPrivateClaudeAccountLabel,
} from "../../../../../components/claudeAccountDisplay";
import {
  localClaudeReconciliationOutcome,
  useClaudeReconciliation,
} from "../../../../../hooks/useClaudeReconciliation";
import { EVENTS } from "../../../../../types/generated/bridgeNames";

export function ClaudeAccountsSection({
  t,
  language = "english",
  hidePersonalInfo = false,
  showAsUsed = false,
  resetTimeRelative = true,
  claudeSwapEnabled = false,
  claudeSwapExecutablePath = "",
  claudeSwapSource = "claude-swap",
}: {
  t: (key: LocaleKey) => string;
  language?: Language;
  hidePersonalInfo?: boolean;
  showAsUsed?: boolean;
  resetTimeRelative?: boolean;
  /** Settings `claudeSwapEnabled`; the claude-swap list renders only while on. */
  claudeSwapEnabled?: boolean;
  claudeSwapExecutablePath?: string;
  claudeSwapSource?: ClaudeSwapAccountSource;
}) {
  const [accounts, setAccounts] = useState<ClaudeAccount[]>([]);
  const [busy, setBusy] = useState(false);
  const [loggingIn, setLoggingIn] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);
  const [operation, setOperation] = useState<{ generation: number; success?: LocaleKey } | null>(null);
  const { snapshot, accept, reconciling } = useClaudeReconciliation();
  const mounted = useRef(false);
  const load = useCallback(async () => {
    const next = await claudeAccountsList();
    if (mounted.current) setAccounts(next);
  }, []);
  useEffect(() => {
    mounted.current = true;
    const reload = () => {
      void load().catch(e => {
        if (mounted.current) setError(String(e));
      });
    };
    reload();
    const unlisten = listen(EVENTS.CLAUDE_ACCOUNTS_UPDATED, reload);
    return () => {
      mounted.current = false;
      void unlisten.then(fn => fn());
    };
  }, [load]);
  useEffect(() => {
    const outcome = localClaudeReconciliationOutcome(snapshot, operation?.generation ?? null);
    if (!outcome) return;
    if (outcome.status === "failed") {
      setMessage(null);
      setError(outcome.detail);
    } else if (operation) {
      if (operation.success) setMessage(t(operation.success));
      setError(null);
    }
  }, [operation, snapshot, t]);
  const run = async (
    action: () => Promise<void | ClaudeReconciliationSnapshot>,
    success?: LocaleKey,
  ) => {
    setBusy(true);
    setError(null);
    setMessage(null);
    try {
      const result = await action();
      await load();
      if (result) {
        setOperation({ generation: result.generation, success });
        accept(result);
      } else if (mounted.current && success) {
        setMessage(t(success));
      }
    } catch (e) {
      if (mounted.current) setError(String(e));
    } finally {
      if (mounted.current) {
        setBusy(false);
        setLoggingIn(false);
      }
    }
  };
  const accountOrdinals = buildAccountOrdinals(accounts);
  return (
    <>
      <section className="provider-detail-section codex-accounts">
        <h4>{t("ClaudeAccountsTitle")}</h4>
        <p className="settings-section__hint">{t("ClaudeAccountsHint")}</p>
        {error && <div className="provider-detail-error" role="alert">{error}</div>}
        {message && <div className="provider-detail-note" role="status">{message}</div>}
        {reconciling && <p role="status">{t("ClaudeAccountsReconciling")}</p>}
        {loggingIn && <p role="status">{t("ClaudeAccountsSigningIn")}</p>}
        {accounts.length === 0 && <p>{t("ClaudeAccountsEmpty")}</p>}
        <ul className="credential-list">
          {accounts.map(account => {
            const privateLabel = buildPrivateClaudeAccountLabel(
              account,
              accountOrdinals[account.id],
              hidePersonalInfo,
              t("Account"),
            );
            return (
            <li className="credential-card" key={account.id}>
              <div className="credential-card__header">
                <div className="credential-card__info">
                  <strong title={privateLabel.tooltip}>{privateLabel.label}</strong>
                  <span className="credential-card__meta">
                    {[
                      hidePersonalInfo || account.organization?.includes(account.email)
                        ? null
                        : account.organization,
                      account.plan,
                    ].filter(Boolean).join(" · ")}
                  </span>
                  <ClaudeAccountUsage
                    account={account}
                    t={t}
                    showAsUsed={showAsUsed}
                    resetTimeRelative={resetTimeRelative}
                  />
                  {account.isActive && (
                    <span className="credential-card__badge credential-card__badge--set">
                      {t("TokenAccountActive")}
                    </span>
                  )}
                </div>
                <div className="credential-card__actions">
                  {account.needsAuthentication && <button
                    className="credential-btn credential-btn--secondary"
                    disabled={busy || reconciling}
                    aria-label={`${t("CodexAccountsReauthenticateButton")}: ${privateLabel.label}`}
                    onClick={() => {
                      setLoggingIn(true);
                      void run(() => claudeAccountReauthenticate(account.id));
                    }}
                  >{t("CodexAccountsReauthenticateButton")}</button>}
                  {!account.isActive && account.isSaved && (
                    <button
                      className="credential-btn credential-btn--primary"
                      disabled={busy || reconciling}
                      onClick={() => void run(() => claudeAccountSwitch(account.id), "ClaudeAccountsSwitched")}
                    >
                      {t("CodexAccountsSwitchButton")}
                    </button>
                  )}
                  {!account.isSaved && (
                    <button
                      className="credential-btn credential-btn--secondary"
                      disabled={busy || reconciling}
                      onClick={() => void run(claudeAccountSaveCurrent)}
                    >
                      {t("ClaudeAccountsSaveCurrent")}
                    </button>
                  )}
                  {account.isSaved && (
                    <button
                      className="credential-btn credential-btn--danger"
                      disabled={busy || reconciling}
                      onClick={() => void run(() => claudeAccountRemove(account.id))}
                    >
                      {t("CodexAccountsRemoveButton")}
                    </button>
                  )}
                </div>
              </div>
            </li>
            );
          })}
        </ul>
        <button
          className="credential-btn credential-btn--primary"
          disabled={busy || reconciling}
          onClick={() => {
            setLoggingIn(true);
            void run(claudeAccountAdd, "ClaudeAccountsAdded");
          }}
        >
          {t("CodexAccountsAddButton")}
        </button>
        {loggingIn && (
          <button
            className="credential-btn credential-btn--secondary"
            onClick={() => void claudeAccountCancelLogin().catch(e => setError(String(e)))}
          >
            {t("ClaudeAccountsCancelLogin")}
          </button>
        )}
      </section>
      <ClaudeSwapAccountsSection
        t={t}
        language={language}
        enabled={claudeSwapEnabled}
        executablePath={claudeSwapExecutablePath}
        source={claudeSwapSource}
        showAsUsed={showAsUsed}
        hidePersonalInfo={hidePersonalInfo}
      />
    </>
  );
}
