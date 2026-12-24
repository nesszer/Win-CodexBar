import type { ProviderDetail } from "../../../../types/bridge";
import type { LocaleKey } from "../../../../i18n/keys";
import type { LoginProgress } from "../../../../hooks/useLoginPhase";
import { LoginProgressNotice } from "../../LoginProgressNotice";

interface Props {
  provider: Pick<ProviderDetail, "dashboardUrl" | "statusPageUrl" | "buyCreditsUrl">;
  busy: boolean;
  onSwitchAccount: () => void;
  onOpenDashboard: () => void;
  onOpenStatusPage: () => void;
  onBuyCredits: () => void;
  /** Sign-in progress for "Switch account…", shown under the link row. */
  loginProgress?: LoginProgress | null;
  /** Records a manual Copy code for the progress above. */
  onCodeCopied?: (code: string) => void;
  /** Antigravity with automatic usage: adds the "Login with Google" row. */
  showAgyLogin?: boolean;
  t: (key: LocaleKey) => string;
}

/**
 * Windows-only link row at the end of the Usage group. Refresh lives in the
 * header; links without a URL on the provider are omitted, and the row
 * renders nothing when no link applies.
 */
export function QuickActionsSection({
  provider,
  busy,
  onSwitchAccount,
  onOpenDashboard,
  onOpenStatusPage,
  onBuyCredits,
  loginProgress = null,
  onCodeCopied,
  showAgyLogin = false,
  t,
}: Props) {
  const links: { key: string; label: LocaleKey; onClick: () => void; disabled?: boolean }[] = [];
  if (provider.dashboardUrl) {
    links.push({ key: "switch", label: "ActionSwitchAccount", onClick: onSwitchAccount, disabled: busy });
    links.push({ key: "dashboard", label: "ActionUsageDashboard", onClick: onOpenDashboard });
  }
  if (provider.statusPageUrl) {
    links.push({ key: "status", label: "ActionStatusPage", onClick: onOpenStatusPage });
  }
  if (provider.buyCreditsUrl) {
    links.push({ key: "credits", label: "ActionBuyCredits", onClick: onBuyCredits });
  }
  if (showAgyLogin) {
    links.push({ key: "agy-login", label: "ActionLoginWithGoogle", onClick: onSwitchAccount, disabled: busy });
  }
  if (links.length === 0) return null;

  return (
    <>
      <div className="provider-detail-links">
        {links.map((link) => (
          <button
            key={link.key}
            type="button"
            className="provider-detail-link-btn"
            disabled={link.disabled}
            onClick={link.onClick}
          >
            {t(link.label)}
          </button>
        ))}
      </div>
      {showAgyLogin && <p className="provider-detail-helper">{t("AntigravityLoginHint")}</p>}
      {/* Upstream shows the progress as the "Switch account" subtitle. */}
      {loginProgress && (
        <LoginProgressNotice
          progress={loginProgress}
          t={t}
          textClassName="provider-detail-helper"
          buttonClassName="provider-detail-link-btn"
          blockClassName="provider-detail-login-progress"
          onCodeCopied={onCodeCopied}
        />
      )}
    </>
  );
}
