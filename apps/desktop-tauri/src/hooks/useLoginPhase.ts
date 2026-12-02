import { useCallback, useEffect, useState } from "react";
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
}

/**
 * Sign-in progress for one provider from `login-phase` events. Events for
 * other providers are ignored. Call `clear` when the login command settles,
 * so a failure that never sends a final phase still ends the progress.
 */
export function useLoginPhase(providerId: string | null | undefined): {
  progress: LoginProgress | null;
  clear: () => void;
} {
  const [progress, setProgress] = useState<LoginProgress | null>(null);

  useEffect(() => {
    setProgress(null);
  }, [providerId]);

  useTauriEvent<LoginPhasePayload>(
    EVENTS.LOGIN_PHASE,
    ({ payload }) => {
      if (!providerId || payload.providerId !== providerId) return;
      if (payload.phase === "requesting" || payload.phase === "waiting-browser") {
        setProgress({ phase: payload.phase, authLink: payload.authLink });
      } else {
        setProgress(null);
      }
    },
    [providerId],
  );

  const clear = useCallback(() => setProgress(null), []);
  return { progress, clear };
}

/** Upstream wording: "Requesting login…" and "Waiting in browser…". */
export function loginPhaseLabelKey(phase: ActiveLoginPhase): LocaleKey {
  return phase === "requesting" ? "LoginPhaseRequesting" : "LoginPhaseWaitingBrowser";
}
