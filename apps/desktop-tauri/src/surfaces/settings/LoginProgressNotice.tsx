import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { clipboardWriter, loginPhaseLabelKey, type LoginProgress } from "../../hooks/useLoginPhase";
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
  /** Called after Copy code put `code` on the clipboard. */
  onCodeCopied?: (code: string) => void;
}

/**
 * The sign-in status line ("Waiting in browser…"). For a device login it adds
 * the code (upstream's `copilot_device_code` "copied to clipboard" line once
 * the copy succeeded, a plain "Device code:" line otherwise), where to enter
 * it, the first line of `copilot_waiting_text`, and a Copy code button.
 */
export function LoginProgressNotice({
  progress,
  t,
  textClassName,
  buttonClassName,
  blockClassName,
  onCodeCopied,
}: Props) {
  const label = t(loginPhaseLabelKey(progress.phase));
  const code = progress.phase === "waiting-browser" ? progress.userCode : null;
  if (!code) {
    return (
      <p className={textClassName} role="status">
        {label}
      </p>
    );
  }
  const codeKey: LocaleKey = progress.codeCopy === "copied" ? "CopilotDeviceCodeCopied" : "CopilotDeviceCode";
  // One block, so a host that rules off each child keeps this as one row, and
  // one status region, so the code and where to enter it are announced too.
  return (
    <div className={["login-progress", blockClassName].filter(Boolean).join(" ")} role="status">
      <p className={textClassName}>{label}</p>
      <p className={textClassName}>
        <span>{withValue(t(codeKey), <strong>{code}</strong>)}</span>
        <CopyCodeButton
          // Keyed by code, so a new code gets a fresh button and a late
          // "Copied" from the previous code never lands on it.
          key={code}
          code={code}
          t={t}
          className={`${buttonClassName} login-progress__copy`}
          onCopied={onCodeCopied}
        />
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
  onCopied,
}: {
  code: string;
  t: (key: LocaleKey) => string;
  className: string;
  onCopied?: (code: string) => void;
}) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | null>(null);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      if (timer.current != null) window.clearTimeout(timer.current);
    };
  }, []);
  // "Copied" only after the clipboard took the code; a failure leaves the
  // button as it was so it can be tried again.
  const handleCopy = useCallback(async () => {
    const writeText = clipboardWriter();
    if (!writeText) return;
    try {
      await writeText(code);
    } catch {
      return;
    }
    // The parent records the copy even if this button is gone by now
    // (`settleCopy` ignores a copy for an obsolete code).
    onCopied?.(code);
    // The clipboard write can finish after the button unmounted; a timer
    // started then would outlive the unmount cleanup.
    if (!mounted.current) return;
    setCopied(true);
    if (timer.current != null) window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setCopied(false), 900);
  }, [code, onCopied]);
  return (
    <button type="button" className={className} onClick={() => void handleCopy()}>
      {copied ? t("PanelCopied") : t("CopilotCopyCode")}
    </button>
  );
}
