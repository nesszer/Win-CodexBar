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

interface LoginState {
  providerId: string;
  progress: LoginProgress;
}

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
 * A device code is copied once when it arrives, as upstream does before
 * opening the browser. The native side copies it first and says so with
 * `userCodeCopied`; otherwise the page tries itself. `codeCopy` reports how
 * that went, and `markCodeCopied` records a later manual copy.
 */
export function useLoginPhase(providerId: string | null | undefined): {
  progress: LoginProgress | null;
  clear: () => void;
  markCodeCopied: (code: string) => void;
} {
  // Progress, including the code's copy result, is stored with the provider
  // it belongs to, so neither shows for another provider or a later code, not
  // even for one render. The ref mirrors it for event and clipboard callbacks.
  const [state, setState] = useState<LoginState | null>(null);
  const current = useRef<LoginState | null>(null);
  const commit = useCallback((next: LoginState | null) => {
    current.current = next;
    setState(next);
  }, []);

  /**
   * Records a copy result, if that provider still shows that code. Once any
   * copy of the code succeeded, a later failure (say, the automatic write
   * rejecting after a manual copy) does not undo it.
   */
  const settleCopy = useCallback(
    (owner: string, code: string, codeCopy: CodeCopyState) => {
      const prev = current.current;
      if (!prev || prev.providerId !== owner || prev.progress.userCode !== code) return;
      if (prev.progress.codeCopy === "copied") return;
      commit({ ...prev, progress: { ...prev.progress, codeCopy } });
    },
    [commit],
  );

  // Drop it too, so returning to the provider later never revives old progress.
  useEffect(() => {
    commit(null);
  }, [providerId, commit]);

  useTauriEvent<LoginPhasePayload>(
    EVENTS.LOGIN_PHASE,
    ({ payload }) => {
      if (!providerId || payload.providerId !== providerId) return;
      if (payload.phase !== "requesting" && payload.phase !== "waiting-browser") {
        commit(null);
        return;
      }
      const userCode = payload.userCode ?? null;
      const prev = current.current;
      // A repeated event for the code on screen neither copies again nor
      // resets its result; a new code starts over.
      const sameCode = userCode !== null && prev?.providerId === providerId && prev.progress.userCode === userCode;
      // The native copy already worked: show it and skip the page's write, which
      // WebView2 would refuse while Settings is out of focus.
      const nativeCopied = payload.userCodeCopied === true;
      const writeText = userCode && !sameCode && !nativeCopied ? clipboardWriter() : null;
      let codeCopy: CodeCopyState | null = null;
      if (userCode)
        codeCopy = nativeCopied
          ? "copied"
          : sameCode
            ? (prev?.progress.codeCopy ?? null)
            : writeText
              ? "pending"
              : "failed";
      commit({ providerId, progress: { phase: payload.phase, authLink: payload.authLink, userCode, codeCopy } });
      if (userCode && writeText) {
        writeText(userCode).then(
          () => settleCopy(providerId, userCode, "copied"),
          () => settleCopy(providerId, userCode, "failed"),
        );
      }
    },
    [providerId, commit, settleCopy],
  );

  const clear = useCallback(() => commit(null), [commit]);
  const markCodeCopied = useCallback(
    (code: string) => {
      if (providerId) settleCopy(providerId, code, "copied");
    },
    [providerId, settleCopy],
  );
  const progress = state && state.providerId === providerId ? state.progress : null;
  return { progress, clear, markCodeCopied };
}

/** Upstream wording: "Requesting login…" and "Waiting in browser…". */
export function loginPhaseLabelKey(phase: ActiveLoginPhase): LocaleKey {
  return phase === "requesting" ? "LoginPhaseRequesting" : "LoginPhaseWaitingBrowser";
}
