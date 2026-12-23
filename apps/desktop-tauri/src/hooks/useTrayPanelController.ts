import { useCallback, useEffect, useMemo, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { BootstrapState, TrayPanelStyle } from "../types/bridge";
import {
  beginFlyoutGesture,
  dismissTrayPanel,
  endFlyoutGesture,
  getAppInfo,
  getProviderDetail,
  getSystemAccentColor,
  openProviderDashboard,
  openProviderStatusPage,
  openSettingsWindow,
  quitApp as quitApplication,
  reorderProviders,
} from "../lib/tauri";
import { useProviders } from "./useProviders";
import { useProviderStatuses } from "./useProviderStatuses";
import { useSettings } from "./useSettings";
import { useUpdateState } from "./useUpdateState";
import { useLocale } from "./useLocale";
import { useNow } from "./useNow";
import { useProviderSwitcherKeys } from "./useProviderSwitcherKeys";
import { useSurfaceTarget } from "./useSurfaceMode";
import { useTrayPanelLayout } from "./useTrayPanelLayout";
import { useResolvedTheme } from "./useTheme";
import { EVENTS } from "../types/generated/bridgeNames";
import type { MenuFooterRow } from "../components/MenuSurface";
import { accountMenuAction } from "../lib/accountMenuRow";
import { orderProviderSnapshots } from "../lib/providerOrder";
import { clampTrayPanelWidth, clampTrayScalePercent } from "../lib/trayScale";
import { selectOverviewProviders } from "../lib/overviewProviders";
import { serviceStatusLine } from "../lib/serviceStatus";
import {
  hydrateProviderSlots,
  orderedEnabledProviderSlots,
} from "../lib/trayProviders";

const TRAY_INITIAL_REFRESH_DELAY_MS = 250;
const DENSE_OVERVIEW_THRESHOLD = 32;

interface ProviderLinks {
  providerId: string;
  dashboard: boolean;
  statusPage: boolean;
}

/**
 * Controller for the tray flyout surface — state, memos, effects, and
 * handlers. JSX stays in `TrayPanel`.
 */
export function useTrayPanelController(state: BootstrapState) {
  const { settings, update } = useSettings(state.settings);
  // Dragging a panel edge previews a width before it is saved; the saved width
  // takes over again as soon as settings change.
  const savedWidth = clampTrayPanelWidth(settings.trayPanelWidth);
  const [dragWidth, setDragWidth] = useState<number | null>(null);
  useEffect(() => {
    setDragWidth(null);
  }, [savedWidth]);
  const panelWidth = dragWidth ?? savedWidth;
  const {
    providers,
    isRefreshing,
    refreshingProviderIds,
    refresh,
    hasCachedData,
    hasLoadedCache,
  } = useProviders({
    initialRefreshDelayMs: TRAY_INITIAL_REFRESH_DELAY_MS,
    forceRefreshOnMount: settings.refreshAllProvidersOnMenuOpen,
  });
  const { updateState, checkNow, download, apply, dismiss, openRelease } =
    useUpdateState();

  const { t } = useLocale();
  const surfaceTarget = useSurfaceTarget("trayPanel");

  const trayScale = clampTrayScalePercent(settings.trayScalePercent) / 100;
  const panelStyle: TrayPanelStyle = settings.trayPanelStyle === "classic" ? "classic" : "modern";
  // The panel's theme: an explicit Light or Dark as set, `auto` the Windows app
  // theme (like the Settings window). Null until the first Windows read answers;
  // the panel stays hidden until then. The flyout is hidden and shown rather
  // than remounted, and WebView2 keeps reporting the page as visible while the
  // window is hidden (measured: no visibilitychange, timers keep running), so a
  // fast poll would run all day (#1282). Instead the shell re-checks the theme
  // natively right before it shows the panel again and then sends
  // TRAY_PANEL_SHOWN, which re-reads it here; the default slow poll covers a
  // change while the panel stays open.
  const panelTheme = useResolvedTheme(settings.theme, {
    refreshEvent: EVENTS.TRAY_PANEL_SHOWN,
  });

  const [appVersion, setAppVersion] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    void getAppInfo().then(
      (info) => {
        if (!cancelled) setAppVersion(info.version);
      },
      () => {},
    );
    return () => {
      cancelled = true;
    };
  }, []);

  const [accentColor, setAccentColor] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    const readAccent = () => {
      void getSystemAccentColor().then(
        (color) => {
          if (!cancelled) setAccentColor(color);
        },
        () => {},
      );
    };
    readAccent();
    window.addEventListener("focus", readAccent);
    return () => {
      cancelled = true;
      window.removeEventListener("focus", readAccent);
    };
  }, []);

  const sorted = useMemo(
    () =>
      orderProviderSnapshots(
        providers,
        state.providers,
        settings.enabledProviders,
        settings.providerOrder,
      ),
    [providers, settings.enabledProviders, settings.providerOrder, state.providers],
  );
  const denseProviderSlots = useMemo(
    () =>
      orderedEnabledProviderSlots(
        state.providers,
        settings.enabledProviders,
        sorted,
        settings.providerOrder,
      ),
    [settings.enabledProviders, settings.providerOrder, sorted, state.providers],
  );
  const providersById = useMemo(
    () => new Map(sorted.map((provider) => [provider.providerId, provider])),
    [sorted],
  );
  const initialProviderId =
    surfaceTarget?.kind === "provider" ? surfaceTarget.providerId : null;

  // null = overview (all providers), string = single provider detail
  const [selectedProviderId, setSelectedProviderId] = useState<string | null>(
    initialProviderId,
  );
  const [gridExpanded, setGridExpanded] = useState(false);
  const minimalOverview =
    selectedProviderId === null && sorted.length > 0 && settings.overviewLayout === "minimal";
  const expectsDenseOverview =
    selectedProviderId === null &&
    !minimalOverview &&
    !gridExpanded &&
    settings.enabledProviders.length + 1 > DENSE_OVERVIEW_THRESHOLD;
  const denseTrayProviders = useMemo(() => {
    if (!expectsDenseOverview) return sorted;
    return hydrateProviderSlots(denseProviderSlots, providersById);
  }, [denseProviderSlots, expectsDenseOverview, providersById, sorted]);

  // What the switcher grid displays: the dense overview shows hydrated slots
  // (with placeholders); everything else shows the sorted providers.
  const gridProviders = expectsDenseOverview ? denseTrayProviders : sorted;

  useEffect(() => {
    setSelectedProviderId(initialProviderId);
  }, [initialProviderId]);

  // Cards to display based on mode
  // Overview: all providers in the grid — non-error first, then errors
  // Detail: only the selected provider's card (macOS shows single provider)
  const visibleProviders = useMemo(() => {
    if (selectedProviderId === null) {
      // Overview: show providers in the same Settings/catalog order as the grid.
      if (sorted.length + 1 > DENSE_OVERVIEW_THRESHOLD && !gridExpanded && !minimalOverview) {
        return denseTrayProviders.slice(0, 4);
      }
      // Settings > Menu Bar > Overview providers: the chosen ones, else the first six.
      return selectOverviewProviders(sorted, settings.mergedOverviewSelectedProviders ?? []);
    }
    // Detail: show ONLY the selected provider (macOS behavior — no appended errors)
    const match = sorted.find((p) => p.providerId === selectedProviderId);
    if (!match) {
      return sorted;
    }
    return [match];
  }, [
    denseTrayProviders,
    sorted,
    selectedProviderId,
    gridExpanded,
    minimalOverview,
    settings.mergedOverviewSelectedProviders,
  ]);

  const actionProvider =
    selectedProviderId !== null
      ? (providersById.get(selectedProviderId) ?? null)
      : sorted.length === 1
        ? sorted[0]
        : null;
  const actionProviderId = actionProvider?.providerId ?? null;
  const [providerLinks, setProviderLinks] = useState<ProviderLinks | null>(null);
  useEffect(() => {
    if (actionProviderId === null) return;
    let cancelled = false;
    void getProviderDetail(actionProviderId)
      .then(
        (detail) => ({
          dashboard: Boolean(detail.dashboardUrl),
          statusPage: Boolean(detail.statusPageUrl),
        }),
        () => ({ dashboard: false, statusPage: false }),
      )
      .then((links) => {
        if (!cancelled) setProviderLinks({ providerId: actionProviderId, ...links });
      });
    return () => {
      cancelled = true;
    };
  }, [actionProviderId]);
  const serviceStatuses = useProviderStatuses();
  // Re-read the clock so "updated N ago" status text keeps advancing.
  const nowMs = useNow();
  // macOS `MenuDescriptor.statusLine`: the selected provider, else the first
  // enabled one, whether or not it has a usage snapshot yet. The minimal
  // Overview leaves it out: the line speaks for one provider only.
  const statusLine = minimalOverview
    ? null
    : serviceStatusLine(
        serviceStatuses,
        selectedProviderId ?? denseProviderSlots[0]?.id ?? null,
        t,
        nowMs,
      );
  const links =
    providerLinks !== null && providerLinks.providerId === actionProviderId
      ? providerLinks
      : null;

  const openSettings = useCallback(() => {
    void openSettingsWindow("general").finally(() => {
      void getCurrentWindow().close();
    });
  }, []);
  const openAbout = useCallback(() => {
    void openSettingsWindow("about").finally(() => {
      void getCurrentWindow().close();
    });
  }, []);
  const quitApp = useCallback(() => {
    void quitApplication();
  }, []);

  const actionRows: MenuFooterRow[] = [];
  const accountAction = accountMenuAction(actionProvider);
  if (accountAction !== null) {
    const { settingsTab } = accountAction;
    actionRows.push({
      id: "switchAccount",
      label: t(accountAction.labelKey),
      onClick: () => void openSettingsWindow(settingsTab).catch(() => {}),
    });
  }
  if (links?.dashboard) {
    const { providerId } = links;
    actionRows.push({
      id: "dashboard",
      label: t("TrayMenuUsageDashboard"),
      onClick: () => void openProviderDashboard(providerId).catch(() => {}),
    });
  }
  if (links?.statusPage) {
    const { providerId } = links;
    actionRows.push({
      id: "statusPage",
      label: t("TrayMenuStatusPage"),
      onClick: () => void openProviderStatusPage(providerId).catch(() => {}),
    });
  }
  const settingsRow: MenuFooterRow = {
    id: "settings",
    label: t("MenuSettings"),
    shortcut: "Ctrl+,",
    onClick: openSettings,
  };
  const quitRow: MenuFooterRow = {
    id: "quit",
    label: t("MenuQuit"),
    shortcut: "Ctrl+Q",
    onClick: quitApp,
  };
  const fullFooterGroups: MenuFooterRow[][] = [
    actionRows,
    [
      { id: "refresh", label: t("ActionRefresh"), shortcut: "Ctrl+R", onClick: refresh },
      settingsRow,
      {
        id: "about",
        // The classic menu names the version; the modern one is text-only.
        label:
          panelStyle === "classic" && appVersion
            ? t("MenuAboutVersion").replace("{}", appVersion)
            : t("MenuAbout"),
        onClick: openAbout,
      },
      quitRow,
    ],
  ];
  const footerGroups = minimalOverview ? [[settingsRow, quitRow]] : fullFooterGroups;
  const actionRowIds = actionRows.map((row) => row.id).join(",");

  const layoutKey = useMemo(
    () =>
      [
        selectedProviderId ?? "overview",
        gridExpanded ? "expanded" : "collapsed",
        isRefreshing ? "refreshing" : "idle",
        updateState.status,
        updateState.version ?? "",
        updateState.error ?? "",
        expectsDenseOverview ? "dense" : minimalOverview ? "minimal" : "normal",
        hasLoadedCache ? "cache-ready" : "cache-pending",
        visibleProviders.map((provider) => provider.providerId).join(","),
        actionRowIds,
        statusLine ?? "",
        trayScale,
      ].join("|"),
    [
      selectedProviderId,
      gridExpanded,
      isRefreshing,
      updateState.status,
      updateState.version,
      updateState.error,
      expectsDenseOverview,
      minimalOverview,
      hasLoadedCache,
      visibleProviders,
      actionRowIds,
      statusLine,
      trayScale,
    ],
  );

  const { layoutReady, requestLayout } = useTrayPanelLayout({
    // Waiting for the theme keeps the first reveal from flashing the wrong one.
    canMeasure: (hasLoadedCache || sorted.length > 0) && panelTheme !== null,
    denseOverview: expectsDenseOverview,
    minimalOverview,
    detailMode: selectedProviderId !== null,
    layoutKey,
    zoom: trayScale,
    baseWidth: panelWidth,
    dark: panelTheme === "dark",
    keepHeight: settings.trayPanelKeepHeight ?? false,
  });

  // Keyboard shortcuts
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (
        e.key === "Escape" &&
        !e.ctrlKey &&
        !e.shiftKey &&
        !e.altKey &&
        !e.metaKey
      ) {
        e.preventDefault();
        void dismissTrayPanel().catch(() => {});
        return;
      }
      if (!e.ctrlKey || e.shiftKey || e.altKey || e.metaKey) return;
      switch (e.key.toLowerCase()) {
        case "r":
          e.preventDefault();
          refresh();
          break;
        case ",":
          e.preventDefault();
          openSettings();
          break;
        case "q":
          e.preventDefault();
          quitApp();
          break;
      }
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [refresh, openSettings, quitApp]);

  const handleGridClick = useCallback(
    (providerId: string | null) => {
      setSelectedProviderId(providerId);
    },
    [],
  );
  const gridProviderIds = useMemo(
    () => gridProviders.map((provider) => provider.providerId),
    [gridProviders],
  );
  useProviderSwitcherKeys({
    providerIds: gridProviderIds,
    selectedProviderId,
    onSelect: handleGridClick,
    shortcuts: settings.switcherShortcuts,
  });
  const handleReorder = useCallback((orderedIds: string[]) => {
    void reorderProviders(orderedIds).catch(() => {});
  }, []);
  const handleGestureStart = useCallback(() => {
    void beginFlyoutGesture().catch(() => {});
  }, []);
  const handleGestureEnd = useCallback(() => {
    void endFlyoutGesture().catch(() => {});
  }, []);

  const handleResize = useCallback((width: number) => setDragWidth(width), []);
  const handleResizeEnd = useCallback(
    (width: number) => {
      void update({ trayPanelWidth: width }).catch(() => {});
    },
    [update],
  );

  // Hidden again while an `auto` theme is re-read (the preference came back to
  // Automatic), so a stale theme is never shown.
  const revealClassName = `tray-panel-reveal${
    layoutReady && panelTheme !== null ? " tray-panel-reveal--ready" : ""
  }`;

  return {
    t,
    settings,
    panelStyle,
    panelTheme,
    panelWidth,
    handleResizeStart: handleGestureStart,
    handleResize,
    handleResizeEnd,
    handleResizeGestureEnd: handleGestureEnd,
    isRefreshing,
    refreshingProviderIds,
    refresh,
    hasCachedData,
    trayScale,
    accentColor,
    sorted,
    gridProviders,
    selectedProviderId,
    minimalOverview,
    gridExpanded,
    setGridExpanded,
    visibleProviders,
    layoutReady,
    requestLayout,
    footerGroups,
    statusLine,
    updateState,
    checkNow,
    download,
    apply,
    dismiss,
    openRelease,
    openSettings,
    handleGridClick,
    handleReorder,
    handleGestureStart,
    handleGestureEnd,
    revealClassName,
  };
}
