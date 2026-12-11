// @vitest-environment node
import { describe, expect, it } from "vitest";
import type { UpdateStatePayload } from "../types/bridge";
import { isUpdateStatus, toUpdateState } from "./updateStatus";

const payload = (status: string): UpdateStatePayload => ({
  status,
  version: "1.2.3",
  error: null,
  progress: null,
  releaseUrl: null,
  canDownload: true,
  canApply: false,
  lastCheckedAtMs: 1_700_000_000_000,
});

describe("update status", () => {
  it("accepts every status Rust sends", () => {
    for (const status of ["idle", "checking", "available", "downloading", "ready", "error"]) {
      expect(isUpdateStatus(status)).toBe(true);
    }
  });

  it("rejects unknown and prototype names", () => {
    expect(isUpdateStatus("installing")).toBe(false);
    expect(isUpdateStatus("toString")).toBe(false);
  });

  it("keeps a known status and the rest of the payload", () => {
    expect(toUpdateState(payload("available"))).toEqual(payload("available"));
  });

  it("shows an unknown status as idle", () => {
    expect(toUpdateState(payload("installing"))).toEqual(payload("idle"));
  });
});
