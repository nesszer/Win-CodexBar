import type { UpdateState, UpdateStatePayload, UpdateStatus } from "../types/bridge";

const UPDATE_STATUSES: Record<UpdateStatus, true> = {
  idle: true,
  checking: true,
  available: true,
  downloading: true,
  ready: true,
  error: true,
};

/** True when `value` is a status the update UI knows how to show. */
export function isUpdateStatus(value: string): value is UpdateStatus {
  return Object.prototype.hasOwnProperty.call(UPDATE_STATUSES, value);
}

/** Narrow the wire payload's status; an unknown status shows as idle (no banner, no action). */
export function toUpdateState(payload: UpdateStatePayload): UpdateState {
  return { ...payload, status: isUpdateStatus(payload.status) ? payload.status : "idle" };
}
