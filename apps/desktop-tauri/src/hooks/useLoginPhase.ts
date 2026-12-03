import { useCallback, useEffect, useRef, useState } from "react";
import type { LocaleKey } from "../i18n/keys";
import { EVENTS } from "../types/generated/bridgeNames";
import type { LoginPhase } from "../types/generated/LoginPhase";
import type { LoginPhasePayload } from "../types/generated/LoginPhasePayload";
import { useTauriEvent } from "./useTauriEvent";

/** The phases that show progress; `idle` and `complete` clear it. */
export type ActiveLoginPhase = Extract<LoginPhase, "requesting" | "waiting-browser">;

export interface LoginProgress {
  phase: ActiveLoginPhase;
  authLink: string | null;
  /** Device-login code to type at `authLink` (Copilot); `null` otherwise. */
  userCode: string | null;
}

/**
 * Sign-in progress for one provider from `login-phase` events. Events for
 * other providers are ignored. Call `clear` when the login command settles,
 * so a failure that never sends a final phase still ends the progress.
 * A device code is copied to the clipboard once when it arrives, as upstream
 * does before opening the browser.
 */
export function useLoginPhase(providerId: string | null | undefined): {
  progress: LoginProgress | null;
  clear: () => void;
} {
  // Progress is stored with the provider it belongs to, so a provider change
  // never shows the previous provider's progress, not even for one render.
  const [state, setState] = useState<{ providerId: string; progress: LoginProgress } | null>(null);
  const copiedCode = useRef<string | null>(null);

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
        if (userCode && copiedCode.current !== userCode) {
          copiedCode.current = userCode;
          navigator.clipboard?.writeText(userCode).catch(() => {});
        }
        setState({ providerId, progress: { phase: payload.phase, authLink: payload.authLink, userCode } });
      } else {
        setState(null);
      }
    },
    [providerId],
  );

  const clear = useCallback(() => setState(null), []);
  const progress = state && state.providerId === providerId ? state.progress : null;
  return { progress, clear };
}

/** Upstream wording: "Requesting login…" and "Waiting in browser…". */
export function loginPhaseLabelKey(phase: ActiveLoginPhase): LocaleKey {
  return phase === "requesting" ? "LoginPhaseRequesting" : "LoginPhaseWaitingBrowser";
}
