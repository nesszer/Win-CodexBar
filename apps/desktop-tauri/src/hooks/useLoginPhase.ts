import { useCallback, useEffect, useRef, useState } from "react";
import type { LocaleKey } from "../i18n/keys";
import { EVENTS } from "../types/generated/bridgeNames";
import type { LoginPhase } from "../types/generated/LoginPhase";
import type { LoginPhasePayload } from "../types/generated/LoginPhasePayload";
import { useTauriEvent } from "./useTauriEvent";

/** The phases that show progress; `idle` and `complete` clear it. */
export type ActiveLoginPhase = Extract<LoginPhase, "requesting" | "waiting-browser">;

/**
 * The clipboard's `writeText`, or `null` where the webview has no clipboard
 * (the DOM types claim it always exists).
 */
export function clipboardWriter(): ((text: string) => Promise<void>) | null {
  const clipboard = navigator.clipboard as Clipboard | undefined;
  return typeof clipboard?.writeText === "function" ? (text) => clipboard.writeText(text) : null;
}

/** Clipboard copy of a device code: in flight, done, or not possible. */
export type CodeCopyState = "pending" | "copied" | "failed";

export interface LoginProgress {
  phase: ActiveLoginPhase;
  authLink: string | null;
  /** Device-login code to type at `authLink` (Copilot); `null` otherwise. */
  userCode: string | null;
  /** How copying `userCode` to the clipboard went; `null` without a code. */
  codeCopy: CodeCopyState | null;
}

/**
 * Sign-in progress for one provider from `login-phase` events. Events for
 * other providers are ignored. Call `clear` when the login command settles,
 * so a failure that never sends a final phase still ends the progress.
 * A device code is copied to the clipboard once when it arrives, as upstream
 * does before opening the browser; `codeCopy` reports how that went, and
 * `markCodeCopied` records a later manual copy.
 */
export function useLoginPhase(providerId: string | null | undefined): {
  progress: LoginProgress | null;
  clear: () => void;
  markCodeCopied: (code: string) => void;
} {
  // Progress is stored with the provider it belongs to, so a provider change
  // never shows the previous provider's progress, not even for one render.
  const [state, setState] = useState<{ providerId: string; progress: LoginProgress } | null>(null);
  // The last code sent to the clipboard and how that went, so a repeated
  // event neither copies again nor resets the result.
  const codeCopy = useRef<{ code: string; state: CodeCopyState } | null>(null);

  const setCodeCopy = useCallback((code: string, copyState: CodeCopyState) => {
    if (codeCopy.current?.code !== code) return;
    codeCopy.current = { code, state: copyState };
    setState((prev) =>
      prev && prev.progress.userCode === code ? { ...prev, progress: { ...prev.progress, codeCopy: copyState } } : prev,
    );
  }, []);

  // Drop it too, so returning to the provider later never revives old progress.
  useEffect(() => {
    setState(null);
  }, [providerId]);

  useTauriEvent<LoginPhasePayload>(
    EVENTS.LOGIN_PHASE,
    ({ payload }) => {
      if (!providerId || payload.providerId !== providerId) return;
      if (payload.phase === "requesting" || payload.phase === "waiting-browser") {
        const userCode = payload.userCode ?? null;
        if (userCode && codeCopy.current?.code !== userCode) {
          const writeText = clipboardWriter();
          codeCopy.current = { code: userCode, state: writeText ? "pending" : "failed" };
          writeText?.(userCode).then(
            () => setCodeCopy(userCode, "copied"),
            () => setCodeCopy(userCode, "failed"),
          );
        }
        const copy = userCode ? (codeCopy.current?.state ?? null) : null;
        setState({
          providerId,
          progress: { phase: payload.phase, authLink: payload.authLink, userCode, codeCopy: copy },
        });
      } else {
        setState(null);
      }
    },
    [providerId],
  );

  const clear = useCallback(() => setState(null), []);
  const markCodeCopied = useCallback((code: string) => setCodeCopy(code, "copied"), [setCodeCopy]);
  const progress = state && state.providerId === providerId ? state.progress : null;
  return { progress, clear, markCodeCopied };
}

/** Upstream wording: "Requesting login…" and "Waiting in browser…". */
export function loginPhaseLabelKey(phase: ActiveLoginPhase): LocaleKey {
  return phase === "requesting" ? "LoginPhaseRequesting" : "LoginPhaseWaitingBrowser";
}
