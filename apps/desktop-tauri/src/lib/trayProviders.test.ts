import { describe, expect, it } from "vitest";
import type { ProviderUsageSnapshot } from "../types/bridge";
import {
  hydrateProviderSlots,
  isProviderPlaceholder,
  providerPlaceholder,
} from "./trayProviders";

/** A snapshot the backend produced: a real source label and a real update time. */
function backendSnapshot(error: string | null): ProviderUsageSnapshot {
  return {
    ...providerPlaceholder("codex", "Codex"),
    sourceLabel: "CLI",
    updatedAt: "2026-12-13T10:00:00Z",
    error,
    errorState: error ? "unknown" : "ready",
  };
}

describe("providerPlaceholder", () => {
  it("is a loading placeholder with no error text", () => {
    const placeholder = providerPlaceholder("codex", "Codex");
    expect(placeholder.error).toBeNull();
    expect(isProviderPlaceholder(placeholder)).toBe(true);
  });

  it("tells a placeholder from a backend snapshot, with or without an error", () => {
    expect(isProviderPlaceholder(backendSnapshot(null))).toBe(false);
    expect(isProviderPlaceholder(backendSnapshot("Authentication required"))).toBe(false);
  });

  it("fills a missing slot and keeps a loaded one", () => {
    const loaded = backendSnapshot(null);
    const hydrated = hydrateProviderSlots(
      [
        { id: "codex", displayName: "Codex" },
        { id: "claude", displayName: "Claude" },
      ],
      new Map([["claude", { ...loaded, providerId: "claude", displayName: "Claude" }]]),
    );
    expect(hydrated.map((provider) => provider.providerId)).toEqual(["codex", "claude"]);
    expect(isProviderPlaceholder(hydrated[0])).toBe(true);
    expect(isProviderPlaceholder(hydrated[1])).toBe(false);
  });
});
