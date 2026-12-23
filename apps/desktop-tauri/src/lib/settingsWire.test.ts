// @vitest-environment node
import { describe, expect, it } from "vitest";
import type { ProviderStatusEntryWire, SettingsSnapshotWire } from "../types/bridge";
import { makeSettings } from "../test/fixtures";
import {
  isMetricPreference,
  isSettingsTab,
  isThemePreference,
  toCurrentSurfaceState,
  toDeepSeekPricingStatus,
  toHttpServerSnapshot,
  toLanguageOptions,
  toProviderStatusEntries,
  toSettingsSnapshot,
} from "./settingsWire";

describe("settings wire guards", () => {
  it("rejects unknown and prototype names", () => {
    expect(isThemePreference("dark")).toBe(true);
    expect(isThemePreference("neon")).toBe(false);
    expect(isThemePreference("toString")).toBe(false);
    expect(isThemePreference(undefined)).toBe(false);
  });

  it("accepts named extra metrics and provider tabs only with an id", () => {
    expect(isMetricPreference("weekly")).toBe(true);
    expect(isMetricPreference("extra:gpt-5")).toBe(true);
    expect(isMetricPreference("extra: ")).toBe(false);
    expect(isSettingsTab("providers:codex")).toBe(true);
    expect(isSettingsTab("providers:")).toBe(false);
    expect(isSettingsTab("display")).toBe(false);
  });
});

describe("toSettingsSnapshot", () => {
  it("keeps a known snapshot unchanged", () => {
    const settings = makeSettings({ theme: "dark", overviewLayout: "minimal", providerMetrics: { codex: "extra:spark" } });
    expect(toSettingsSnapshot(settings)).toEqual(settings);
  });

  it("falls back to the Rust default for each unknown value", () => {
    const wire: SettingsSnapshotWire = {
      ...makeSettings(),
      lowPowerModePreference: "sometimes",
      trayIconMode: "rainbow",
      menuBarDisplayMode: "huge",
      overviewLayout: "grid",
      updateChannel: "nightly",
      uiLanguage: "klingon",
      theme: "neon",
      trayPanelStyle: "retro",
      providerMetrics: { codex: "weekly", claude: "bogus" },
      floatBarOrientation: "diagonal",
      floatBarStyle: "docked",
      costSummaryDisplayStyle: "loud",
    };
    expect(toSettingsSnapshot(wire)).toEqual(
      makeSettings({
        lowPowerModePreference: "off",
        trayIconMode: "single",
        menuBarDisplayMode: "detailed",
        overviewLayout: "detailed",
        updateChannel: "stable",
        uiLanguage: "english",
        theme: "auto",
        trayPanelStyle: "modern",
        providerMetrics: { codex: "weekly", claude: "automatic" },
        floatBarOrientation: "horizontal",
        floatBarStyle: "floating",
        costSummaryDisplayStyle: "compact",
      }),
    );
  });
});

describe("surface and status payloads", () => {
  it("opens General for an unknown settings tab and hides an unknown mode", () => {
    expect(
      toCurrentSurfaceState({ mode: "zoomed", target: { kind: "settings", tab: "display" } }),
    ).toEqual({ mode: "hidden", target: { kind: "settings", tab: "general" } });
    expect(
      toCurrentSurfaceState({ mode: "settings", target: { kind: "settings", tab: "providers:codex" } }),
    ).toEqual({ mode: "settings", target: { kind: "settings", tab: "providers:codex" } });
  });

  it("drops unknown languages from the picker", () => {
    expect(
      toLanguageOptions([
        { value: "english", display: "English" },
        { value: "klingon", display: "tlhIngan" },
      ]),
    ).toEqual([{ value: "english", display: "English" }]);
  });

  it("reads an unknown pricing period as standard and keeps null", () => {
    expect(toDeepSeekPricingStatus(null)).toBeNull();
    expect(toDeepSeekPricingStatus({ period: "lunar" } as never)?.period).toBe("standard");
  });

  it("reads an unknown service indicator as unknown", () => {
    const entries = [
      { providerId: "codex", status: { indicator: "apocalyptic" } },
      { providerId: "claude", status: null },
    ] as unknown as ProviderStatusEntryWire[];
    const [codex, claude] = toProviderStatusEntries(entries);
    expect(codex.status?.indicator).toBe("unknown");
    expect(claude.status).toBeNull();
  });

  it("reads an unknown HTTP server identity as redacted", () => {
    const snapshot = toHttpServerSnapshot({ config: { identity: "everything" } } as never);
    expect(snapshot.config.identity).toBe("redacted");
  });
});
