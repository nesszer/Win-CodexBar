import { renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import * as tauri from "../lib/tauri";
import { useUpdateState } from "./useUpdateState";

vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

afterEach(() => vi.restoreAllMocks());

it("stays idle when the first state load fails", async () => {
  // Vitest fails the run on an unhandled rejection, so a missing catch fails here.
  const load = vi.spyOn(tauri, "getUpdateState").mockRejectedValue(new Error("no backend"));
  const { result } = renderHook(() => useUpdateState());
  expect(load).toHaveBeenCalledOnce();
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(result.current.updateState.status).toBe("idle");
});
