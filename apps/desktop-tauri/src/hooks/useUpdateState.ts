import { useCallback, useEffect, useState } from "react";
import type { UpdateState, UpdateStatePayload } from "../types/bridge";
import { toUpdateState } from "../lib/updateStatus";
import {
  checkForUpdates,
  downloadUpdate,
  applyUpdate,
  dismissUpdate,
  openReleasePage,
  getUpdateState,
} from "../lib/tauri";
import { useTauriEvent } from "./useTauriEvent";
import { EVENTS } from "../types/generated/bridgeNames";

export interface UseUpdateStateResult {
  /** Current update lifecycle state from the backend. */
  updateState: UpdateState;
  /** Trigger an update check manually. */
  checkNow: () => void;
  /** Start downloading an available update. */
  download: () => void;
  /** Launch the downloaded installer and exit. */
  apply: () => void;
  /** Dismiss the current update notification. */
  dismiss: () => void;
  /** Open the release page in the default browser. */
  openRelease: () => void;
}

const IDLE_PAYLOAD: UpdateState = {
  status: "idle",
  version: null,
  error: null,
  progress: null,
  releaseUrl: null,
  canDownload: false,
  canApply: false,
  lastCheckedAtMs: null,
};

/**
 * Subscribe to the backend update-state lifecycle.
 *
 * On mount the hook loads the current state, then listens for
 * `update-state-changed` events emitted by the Rust backend.
 */
export function useUpdateState(): UseUpdateStateResult {
  const [updateState, setUpdateState] =
    useState<UpdateState>(IDLE_PAYLOAD);

  const checkNow = useCallback(() => {
    checkForUpdates()
      .then((payload) => setUpdateState(toUpdateState(payload)))
      .catch(() => {});
  }, []);

  const download = useCallback(() => {
    downloadUpdate()
      .then((payload) => setUpdateState(toUpdateState(payload)))
      .catch(() => {});
  }, []);

  const apply = useCallback(() => {
    applyUpdate().catch(() => {});
  }, []);

  const dismiss = useCallback(() => {
    dismissUpdate()
      .then((payload) => setUpdateState(toUpdateState(payload)))
      .catch(() => {});
  }, []);

  const openRelease = useCallback(() => {
    openReleasePage().catch(() => {});
  }, []);

  useEffect(() => {
    let cancelled = false;

    getUpdateState()
      .then((s) => {
        if (!cancelled) setUpdateState(toUpdateState(s));
      })
      .catch(() => {});

    return () => {
      cancelled = true;
    };
  }, []);

  useTauriEvent<UpdateStatePayload>(EVENTS.UPDATE_STATE_CHANGED, (event) => setUpdateState(toUpdateState(event.payload)), []);

  return { updateState, checkNow, download, apply, dismiss, openRelease };
}
