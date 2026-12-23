import { useCallback, useEffect, useRef, useState } from "react";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import {
  getWorkAreaRect,
  reanchorTrayPanel,
  revealTrayPanelWindow,
} from "../lib/tauri";
import {
  decideTrayHeight,
  EMPTY_AUTOFIT_STATE,
  recordAutoFitCommit,
  type TrayAutoFitState,
} from "../lib/traySizing";
import { TRAY_PANEL_WIDTH_DEFAULT, fitTrayWidthToWorkArea } from "../lib/trayScale";
import { useTauriEvent } from "./useTauriEvent";
import { EVENTS } from "../types/generated/bridgeNames";

const TRAY_MAX_MEASURE_HEIGHT = 920;
const TRAY_OVERVIEW_MIN_HEIGHT = 200;
const TRAY_MINIMAL_OVERVIEW_MIN_HEIGHT = 80;
const TRAY_DETAIL_MIN_HEIGHT = 420;
const TRAY_DENSE_OVERVIEW_HEIGHT = 776;
const TRAY_HEIGHT_SLACK = 1;

export interface TrayPanelLayoutOptions {
  canMeasure: boolean;
  denseOverview: boolean;
  /** The one-line-per-provider Overview, which fits below the usual minimum height. */
  minimalOverview?: boolean;
  detailMode: boolean;
  layoutKey: string;
  zoom?: number;
  /** Panel width in px at 100 % scale (Settings, or a drag in progress). */
  baseWidth?: number;
  /**
   * Whether the panel is dark. The reveal hands it to the shell, which
   * applies the matching native fill and border before it shows the window.
   */
  dark?: boolean;
  /** Never shrink while the panel is open (#1349). */ keepHeight?: boolean;
}

export interface TrayPanelLayout {
  layoutReady: boolean;
  requestLayout: () => void;
}

export function useTrayPanelLayout({
  canMeasure,
  denseOverview,
  minimalOverview = false,
  detailMode,
  layoutKey,
  zoom = 1,
  baseWidth = TRAY_PANEL_WIDTH_DEFAULT,
  dark = false,
  keepHeight = false,
}: TrayPanelLayoutOptions): TrayPanelLayout {
  // Read at reveal time; a theme change alone needs no new layout pass.
  const darkRef = useRef(dark);
  darkRef.current = dark;
  const [layoutReady, setLayoutReady] = useState(false);
  const [layoutRevision, setLayoutRevision] = useState(0);
  const [nativeScaleRevision, setNativeScaleRevision] = useState(0);
  const fittedScaleRevisionRef = useRef(0);
  const reanchorPendingRef = useRef(false);
  const layoutReadyRef = useRef(false);
  const resizeRunRef = useRef(0);
  const activeResizeRef = useRef<Promise<void>>(Promise.resolve());
  const layoutTimerRef = useRef<number | undefined>(undefined);
  const mountedRef = useRef(false);
  const lastSizeRef = useRef<{ width: number; height: number } | null>(null);
  const programmaticInFlightRef = useRef(0);
  const sizingStateRef = useRef<TrayAutoFitState>(EMPTY_AUTOFIT_STATE);
  const panelOpenRef = useRef(true);
  const heldHeightRef = useRef(0);

  const applySize = useCallback(async (size: LogicalSize): Promise<void> => {
    const win = getCurrentWindow();
    await win.setSize(size);
    const actual = await win.innerSize();
    lastSizeRef.current = { width: actual.width, height: actual.height };
  }, []);

  const requestLayout = useCallback(() => {
    if (layoutTimerRef.current !== undefined) {
      window.clearTimeout(layoutTimerRef.current);
      layoutTimerRef.current = undefined;
    }
    // Children report layout changes from async callbacks (chart data, rAF)
    // that can land after unmount; a timer armed then outlives the cleanup.
    if (!mountedRef.current) return;
    layoutTimerRef.current = window.setTimeout(() => {
      layoutTimerRef.current = undefined;
      setLayoutRevision((current) => current + 1);
    }, layoutReadyRef.current ? 100 : 16);
  }, []);

  // Declared before the effects that call requestLayout so a StrictMode
  // remount marks the hook mounted before they re-run.
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (layoutTimerRef.current !== undefined) {
        window.clearTimeout(layoutTimerRef.current);
        layoutTimerRef.current = undefined;
      }
    };
  }, []);

  useEffect(() => {
    requestLayout();
  }, [layoutKey, requestLayout]);

  useTauriEvent(EVENTS.TRAY_PANEL_HIDDEN, () => {
    panelOpenRef.current = false;
    heldHeightRef.current = 0;
    // Refit while hidden, so the next open doesn't shrink on screen. With the
    // setting off nothing was held, so there is nothing to refit.
    if (keepHeight) requestLayout();
  }, [keepHeight, requestLayout]);
  // The shell can reopen the panel on another monitor with the same content
  // and scale; measure again so the height cap follows that work area.
  useTauriEvent(EVENTS.TRAY_PANEL_SHOWN, () => {
    panelOpenRef.current = true;
    requestLayout();
  }, [requestLayout]);

  useEffect(() => {
    let active = true;
    const stop = getCurrentWindow().onScaleChanged(() => {
      if (active) setNativeScaleRevision((revision) => revision + 1);
    }).catch(() => undefined);
    return () => {
      active = false;
      void stop.then((unlisten) => unlisten?.());
    };
  }, []);

  useEffect(() => {
    const surface = document.querySelector<HTMLElement>(".menu-surface--tray");
    if (!surface || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      // Measuring lifts the surface/body constraints, which resizes the
      // observed parts. Feeding that back would restart the pass forever.
      if (programmaticInFlightRef.current > 0) return;
      requestLayout();
    });
    for (const part of [
      surface,
      surface.querySelector(".menu-surface__body"),
      surface.querySelector(".menu-surface__footer"),
    ]) {
      if (part) observer.observe(part);
    }
    return () => observer.disconnect();
  }, [requestLayout]);

  useEffect(() => {
    if (!canMeasure) return;

    const minHeight = detailMode
      ? TRAY_DETAIL_MIN_HEIGHT
      : denseOverview
        ? TRAY_DENSE_OVERVIEW_HEIGHT
        : minimalOverview
          ? TRAY_MINIMAL_OVERVIEW_MIN_HEIGHT
          : TRAY_OVERVIEW_MIN_HEIGHT;
    const requestedWidth = Math.round(baseWidth * zoom);

    const resize = async () => {
      const run = ++resizeRunRef.current;
      // A superseded pass can still be suspended with its measuring
      // overrides applied; wait for it so `previous` below is never those.
      const prior = activeResizeRef.current;
      let finished!: () => void;
      activeResizeRef.current = new Promise<void>((resolve) => {
        finished = resolve;
      });
      try {
        await prior;
        if (run !== resizeRunRef.current) return;
        await measure(run);
      } finally {
        finished();
      }
    };

    const measure = async (run: number) => {
      const surface = document.querySelector<HTMLElement>(".menu-surface--tray");
      if (!surface) return;
      const html = document.documentElement;
      const pageBody = document.body;
      const workArea = await getWorkAreaRect().catch(() => null);
      const scale = window.devicePixelRatio > 0 ? window.devicePixelRatio : 1;
      const workHeight = workArea
        ? Math.floor(workArea.height / scale)
        : TRAY_MAX_MEASURE_HEIGHT;
      const maxHeight = Math.max(1, Math.min(TRAY_MAX_MEASURE_HEIGHT, workHeight - 16));
      const floorHeight = Math.min(minHeight, maxHeight);
      const width = fitTrayWidthToWorkArea(
        requestedWidth,
        workArea?.width ?? null,
        window.devicePixelRatio,
      );

      const body = surface.querySelector<HTMLElement>(".menu-surface__body");
      const stack = surface.querySelector<HTMLElement>(".menu-stack");
      const footer = surface.querySelector<HTMLElement>(".menu-surface__footer");

      const previous = {
        htmlOverflow: html.style.overflow,
        bodyOverflow: pageBody.style.overflow,
        bodyMinHeight: pageBody.style.minHeight,
        surfaceMinHeight: surface.style.minHeight,
        surfaceHeight: surface.style.height,
        surfaceMaxHeight: surface.style.maxHeight,
        surfaceOverflow: surface.style.overflow,
        bodyInnerOverflow: body?.style.overflow,
        bodyFlex: body?.style.flex,
        stackOverflow: stack?.style.overflow,
      };
      let committedHeight = false;

      html.style.overflow = "visible";
      pageBody.style.overflow = "visible";
      pageBody.style.minHeight = "0";
      surface.style.minHeight = "0";
      surface.style.height = "auto";
      surface.style.maxHeight = "none";
      surface.style.overflow = "visible";
      if (body) {
        body.style.overflow = "visible";
        body.style.flex = "0 0 auto";
      }
      if (stack) {
        stack.style.overflow = "visible";
      }

      const revealPanel = async () => {
        if (run !== resizeRunRef.current) return;
        layoutReadyRef.current = true;
        setLayoutReady(true);
        await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
        if (run === resizeRunRef.current) {
          await Promise.resolve(revealTrayPanelWindow(darkRef.current)).catch(() => {});
        }
      };

      programmaticInFlightRef.current += 1;
      try {
        const committed = sizingStateRef.current.committed;
        // On wake WebView2 can adopt the new DPI before Tauri converts
        // LogicalSize at that DPI. Refit once the native window catches up.
        const nativeScaleChanged = fittedScaleRevisionRef.current !== nativeScaleRevision;
        if (!layoutReadyRef.current || committed?.width !== width || nativeScaleChanged) {
          const height =
            layoutReadyRef.current && committed ? committed.height : floorHeight;
          await applySize(new LogicalSize(width, height));
          sizingStateRef.current = recordAutoFitCommit(
            nativeScaleChanged ? EMPTY_AUTOFIT_STATE : sizingStateRef.current,
            width,
            height,
            window.devicePixelRatio,
          );
          if (nativeScaleChanged) {
            fittedScaleRevisionRef.current = nativeScaleRevision;
            // A new pass can take over during the frame waits below.
            reanchorPendingRef.current = true;
          }
        }

        await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
        await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));

        if (run !== resizeRunRef.current) return;

        // WebView2 reports bounding rects in rendered px but scrollHeight in
        // the zoomed surface's local px (measured on Edge 154), so the local
        // value is scaled before the two are compared.
        const surfaceRect = surface.getBoundingClientRect();
        const bodyRect = body?.getBoundingClientRect();
        const footerRect = footer?.getBoundingClientRect();
        const spare =
          bodyRect && footerRect
            ? Math.max(0, footerRect.top - bodyRect.bottom)
            : 0;
        const contentBottom = Math.max(
          surfaceRect.top + surface.scrollHeight * zoom,
          surfaceRect.bottom,
        );
        const fitted = Math.min(
          Math.max(Math.ceil(contentBottom - spare) + TRAY_HEIGHT_SLACK, floorHeight),
          maxHeight,
        );
        const height =
          keepHeight && panelOpenRef.current
            ? Math.min(Math.max(fitted, heldHeightRef.current), maxHeight)
            : fitted;
        heldHeightRef.current = height;

        // #261: two-state cycle detection on physical targets. Normal rule
        // commits ANY real change (even +5 physical px); only exact same-
        // frame equality is a no-op, and a bounded A→B→A pair (span ≤8
        // physical, the reporter's 7) locks onto its larger member. The DOM
        // constraint is set AFTER the decision from the RETAINED height, so
        // surface and window never diverge.
        const decision = decideTrayHeight(
          {
            measuredHeight: height,
            expectedWidth: width,
            minHeight: floorHeight,
            maxHeight,
            scaleFactor: window.devicePixelRatio,
            zoom,
            lastAppliedPhysicalHeight: lastSizeRef.current?.height ?? null,
          },
          sizingStateRef.current,
        );
        sizingStateRef.current = decision.state;
        surface.style.maxHeight = `${decision.height / zoom}px`;
        committedHeight = true;

        if (decision.commit) {
          await applySize(new LogicalSize(width, decision.height));
        }
        if (decision.commit || reanchorPendingRef.current) {
          try {
            await reanchorTrayPanel();
            reanchorPendingRef.current = false;
          } catch {
            // Keep a pending DPI reanchor for the next layout pass.
          }
        }

        await revealPanel();
      } catch (error) {
        console.warn("CodexBar tray panel resize failed", error);
        void revealPanel();
      } finally {
        if (!committedHeight) {
          surface.style.maxHeight = previous.surfaceMaxHeight;
        }
        surface.style.minHeight = previous.surfaceMinHeight;
        surface.style.height = previous.surfaceHeight;
        surface.style.overflow = previous.surfaceOverflow;
        html.style.overflow = previous.htmlOverflow;
        pageBody.style.overflow = previous.bodyOverflow;
        pageBody.style.minHeight = previous.bodyMinHeight;
        if (body) {
          body.style.overflow = previous.bodyInnerOverflow ?? "";
          body.style.flex = previous.bodyFlex ?? "";
        }
        if (stack) {
          stack.style.overflow = previous.stackOverflow ?? "";
        }
        window.setTimeout(() => {
          programmaticInFlightRef.current = Math.max(
            0,
            programmaticInFlightRef.current - 1,
          );
        }, 200);
      }
    };

    const timer = window.setTimeout(
      () => void resize(),
      layoutReadyRef.current ? 25 : 0,
    );

    return () => {
      window.clearTimeout(timer);
      resizeRunRef.current += 1;
    };
  }, [canMeasure, denseOverview, minimalOverview, detailMode, layoutRevision, nativeScaleRevision, applySize, zoom, baseWidth, keepHeight]);

  return { layoutReady, requestLayout };
}
