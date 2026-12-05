import { describe, it, expect } from "vitest";
import type { Language, LocaleStrings, SettingsSnapshot } from "./bridge";
import { makeSettings } from "../test/fixtures";

describe("Language type", () => {
  it("accepts supported locale labels as valid union members", () => {
    // Type-level assertion: this assignment must compile (tsc --noEmit gate).
    // Vitest strips types at transform time, so the runtime assertion only
    // exercises value correctness; tsc provides the RED/GREEN gate.
    const lang: Language = "spanish";
    expect(lang).toBe("spanish");
    const langKo: Language = "korean";
    expect(langKo).toBe("korean");
    const langZhTw: Language = "chinesetraditional";
    expect(langZhTw).toBe("chinesetraditional");
    const langRu: Language = "russian";
    expect(langRu).toBe("russian");
    const langTr: Language = "turkish";
    const langPtBr: Language = "portuguesebrazil";
    expect(langTr).toBe("turkish");
    expect(langPtBr).toBe("portuguesebrazil");
    const langUk: Language = "ukrainian";
    expect(langUk).toBe("ukrainian");
  });

  it("allows 'spanish' in LocaleStrings payload", () => {
    const payload: LocaleStrings = {
      language: "spanish",
      entries: { TabGeneral: "General" },
    };
    expect(payload.language).toBe("spanish");
    expect(payload.entries.TabGeneral).toBe("General");

    const payloadKo: LocaleStrings = {
      language: "korean",
      entries: { TabGeneral: "일반" },
    };
    expect(payloadKo.language).toBe("korean");
    expect(payloadKo.entries.TabGeneral).toBe("일반");

    const payloadZhTw: LocaleStrings = {
      language: "chinesetraditional",
      entries: { TabGeneral: "一般" },
    };
    expect(payloadZhTw.language).toBe("chinesetraditional");
    expect(payloadZhTw.entries.TabGeneral).toBe("一般");

    const payloadRu: LocaleStrings = {
      language: "russian",
      entries: { TabGeneral: "Общие" },
    };
    expect(payloadRu.language).toBe("russian");
    expect(payloadRu.entries.TabGeneral).toBe("Общие");

    const payloadTr: LocaleStrings = {
      language: "turkish",
      entries: { TabGeneral: "Genel" },
    };
    expect(payloadTr.language).toBe("turkish");
    expect(payloadTr.entries.TabGeneral).toBe("Genel");

    const payloadUk: LocaleStrings = {
      language: "ukrainian",
      entries: { TabGeneral: "Загальні" },
    };
    expect(payloadUk.language).toBe("ukrainian");
    expect(payloadUk.entries.TabGeneral).toBe("Загальні");
  });

  it("allows 'spanish' in SettingsSnapshot.uiLanguage", () => {
    const snap: SettingsSnapshot = makeSettings({
      enabledProviders: [],
      refreshIntervalSecs: 300,
    adaptiveRefresh: false,
      refreshAllProvidersOnMenuOpen: false,
  lowPowerMode: false,
  statusChecksEnabled: true,
      startAtLogin: false,
      startMinimized: false,
      showNotifications: true,
      soundEnabled: true,
      notificationSoundTheme: "windows",
      notificationSoundPaths: {
        predictiveWarning: null,
        highUsage: null,
        criticalUsage: null,
        exhausted: null,
        statusIssue: null,
        sessionDepleted: null,
        sessionRestored: null,
      },
      highUsageThreshold: 70,
      criticalUsageThreshold: 90,
      predictivePaceWarningEnabled: false,
      predictivePaceWarningLeadHours: 0,
      credentialExpiryNotificationsEnabled: false,
      trayIconMode: "single",
      switcherShowsIcons: true,
      menuBarShowsHighestUsage: true,
      menuBarShowsPercent: true,
      menuBarIconStyle: "percent",
      mergedOverviewSelectedProviders: [],
      mergedOverviewAllAccounts: false,
      quotaWarningMarkersVisible: true,
      workdayTickStyle: "subtle",
      menuBarColorPace: false,
      menuBarColorByProvider: false,
      menuBarPaceReservePositive: false,
      providersSortedAlphabetically: false,
      showAsUsed: false,
      showAllTokenAccountsInMenu: true,
      enableAnimations: true,
      resetTimeRelative: true,
      showResetWhenExhausted: false,
      menuBarDisplayMode: "compact",
      overviewLayout: "detailed",
      windowScalePercent: 125,
      trayScalePercent: 100,
      trayPanelStyle: "modern",
      trayPanelWidth: 310,
      trayPanelAlwaysOnTop: false,
      trayPanelMovable: false,
      powertoysStatusPipeEnabled: false,
      shareUsageWithCli: false,
      hidePersonalInfo: false,
      autoDownloadUpdates: false,
      installUpdatesOnQuit: false,
      globalShortcut: "",
      switcherShortcuts: {},
      codexCustomSessionsDirs: [],
      antigravityAdditionalProfileHomes: [],
      updateChannel: "stable",
      uiLanguage: "spanish",
      uiLanguageFollowsSystem: false,
      theme: "dark",
      claudeAvoidKeychainPrompts: true,
      codexSparkUsageVisible: true,
      disableKeychainAccess: false,
      providerMetrics: {},
      floatBarEnabled: false,
      floatBarOpacity: 0.9,
      floatBarScale: 100,
      floatBarOrientation: "horizontal",
      floatBarStyle: "floating",
      floatBarClickThrough: false,
      floatBarProviderIds: [],
      floatBarDarkText: false,
      floatBarShowResetInline: false,
      floatBarShowCost: false,
      floatBarShowWeekly: false,
      floatBarUseProviderOrder: false,
      claudeDailyRoutinesUsageVisible: true,
      claudeAllowReadingClaudeCodeCredentials: false,
      alibabaTokenPlanRegion: "cn",
      weeklyProgressWorkDays: null,
    costSummaryDisplayStyle: "compact",
    providerAccentColors: {},
    });
    expect(snap.uiLanguage).toBe("spanish");

    const snapKo: SettingsSnapshot = {
      ...snap,
      uiLanguage: "korean",
    };
    expect(snapKo.uiLanguage).toBe("korean");

    const snapZhTw: SettingsSnapshot = {
      ...snap,
      uiLanguage: "chinesetraditional",
    };
    expect(snapZhTw.uiLanguage).toBe("chinesetraditional");

    const snapRu: SettingsSnapshot = {
      ...snap,
      uiLanguage: "russian",
    };
    expect(snapRu.uiLanguage).toBe("russian");
  });
});
