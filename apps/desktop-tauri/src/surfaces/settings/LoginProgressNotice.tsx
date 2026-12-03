import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { loginPhaseLabelKey, type LoginProgress } from "../../hooks/useLoginPhase";
import type { LocaleKey } from "../../i18n/keys";

interface Props {
  progress: LoginProgress;
  t: (key: LocaleKey) => string;
  /** Class of each text line, from the hosting panel. */
  textClassName: string;
  /** Class of the Copy code button, from the hosting panel. */
  buttonClassName: string;
  /** Class of the block that holds a device code's lines, from the hosting panel. */
  blockClassName?: string;
}

/**
 * The sign-in status line ("Waiting in browser…"). For a device login it adds
 * upstream's `copilot_device_code` lines (the code, then where to enter it),
 * the first line of `copilot_waiting_text`, and a Copy code button.
 */
export function LoginProgressNotice({ progress, t, textClassName, buttonClassName, blockClassName }: Props) {
  const status = (
    <p className={textClassName} role="status">
      {t(loginPhaseLabelKey(progress.phase))}
    </p>
  );
  const code = progress.phase === "waiting-browser" ? progress.userCode : null;
  if (!code) return status;
  // One block, so a host that rules off each child keeps this as one row.
  return (
    <div className={["login-progress", blockClassName].filter(Boolean).join(" ")}>
      {status}
      <p className={textClassName}>
        <span>{withValue(t("CopilotDeviceCodeCopied"), <strong>{code}</strong>)}</span>
        <CopyCodeButton code={code} t={t} className={`${buttonClassName} login-progress__copy`} />
      </p>
      {progress.authLink && (
        <p className={textClassName}>{withValue(t("CopilotDeviceCodeVerifyAt"), progress.authLink)}</p>
      )}
      <p className={textClassName}>{t("CopilotDeviceCodeWaiting")}</p>
    </div>
  );
}

/** Fills the locale string's `{}` placeholder with `value` (appended if missing). */
function withValue(template: string, value: ReactNode): ReactNode {
  const at = template.indexOf("{}");
  if (at < 0) {
    return (
      <>
        {template} {value}
      </>
    );
  }
  return (
    <>
      {template.slice(0, at)}
      {value}
      {template.slice(at + 2)}
    </>
  );
}

function CopyCodeButton({
  code,
  t,
  className,
}: {
  code: string;
  t: (key: LocaleKey) => string;
  className: string;
}) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (timer.current != null) window.clearTimeout(timer.current);
    },
    [],
  );
  const handleCopy = useCallback(() => {
    navigator.clipboard?.writeText(code).catch(() => {});
    setCopied(true);
    if (timer.current != null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setCopied(false), 900);
  }, [code]);
  return (
    <button type="button" className={className} onClick={handleCopy}>
      {copied ? t("PanelCopied") : t("CopilotCopyCode")}
    </button>
  );
}
