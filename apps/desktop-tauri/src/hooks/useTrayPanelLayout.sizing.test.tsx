import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TrayPanelLayoutOptions } from "./useTrayPanelLayout";

// #261 hook-level proof of the two-state cycle detection:
//  - stable one-way +5-physical-px changes COMMIT (no blanket deadband);
//  - a bounded 679↔686-physical pair (the reporter's 7-px amplitude) is
//    detected once, converges to the LARGER member, and stops committing;
//  - during suppression the surface's max-height tracks the RETAINED window
//    target (never the freshly measured, smaller candidate → no clipping);
//  - genuine growth/shrink outside the pair clears and commits;
//  - anchors fire exactly on real commits (bottom-anchored flow intact).
//
// Sequencing instead of sleeps: every completed pass marks the surface's
// max-height (it is set on EVERY pass from the decision, suppressed or not),
// so each nudge waits for its own marker value.
const SCALE = 1.25;

const eventListeners = vi.hoisted(() => new Map<string, () => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    eventListeners.set(name, handler);
    return () => eventListeners.delete(name);
  }),
}));

const tauriMocks = vi.hoisted(() => ({
  getWorkAreaRect: vi
    .fn()
    .mockResolvedValue({ x: 0, y: 0, width: 1280, height: 900 }),
  reanchorTrayPanel: vi.fn().mockResolvedValue(undefined),
  revealTrayPanelWindow: vi.fn().mockResolvedValue(undefined),
}));

const windowMocks = vi.hoisted(() => ({
  setSize: vi.fn().mockResolvedValue(undefined),
  innerSize: vi.fn().mockResolvedValue({ width: 310, height: 420 }),
  onScaleChanged: vi.fn<(handler: () => void) => Promise<() => void>>(),
  getCurrentWindow: vi.fn(),
  LogicalSize: vi.fn(function (width: number, height: number) {
    return { width, height };
  }),
  PhysicalSize: vi.fn(function (width: number, height: number) {
    return { width, height };
  }),
}));

vi.mock("../lib/tauri", () => tauriMocks);
vi.mock("@tauri-apps/api/window", () => windowMocks);

import { useTrayPanelLayout } from "./useTrayPanelLayout";

let surface: HTMLElement;
let feedbackObserverCallbacks = 0;
let nativeScale = SCALE;
const scaleListeners = new Set<() => void>();

class StyleFeedbackResizeObserver {
  private mutationObservers: MutationObserver[] = [];

  constructor(private readonly callback: ResizeObserverCallback) {}

  observe(target: Element): void {
    const mutationObserver = new MutationObserver(() => {
      feedbackObserverCallbacks += 1;
      this.callback([], this as unknown as ResizeObserver);
    });
    mutationObserver.observe(target, {
      attributes: true,
      attributeFilter: ["style"],
    });
    this.mutationObservers.push(mutationObserver);
  }

  unobserve(): void {
    this.disconnect();
  }

  disconnect(): void {
    for (const mutationObserver of this.mutationObservers) {
      mutationObserver.disconnect();
    }
    this.mutationObservers = [];
  }
}

function mountSurface(): void {
  document.body.innerHTML = [
    '<div class="menu-surface menu-surface--tray">',
    '<div class="menu-surface__body">',
    '<div class="menu-stack"></div>',
    "</div>",
    '<nav class="menu-surface__footer"></nav>',
    "</div>",
  ].join("");
  surface = document.querySelector<HTMLElement>(".menu-surface--tray")!;
}

function setScrollHeight(px: number): void {
  Object.defineProperty(surface, "scrollHeight", {
    configurable: true,
    get: () => px,
  });
}

function hookProps(overrides: Partial<TrayPanelLayoutOptions> = {}): TrayPanelLayoutOptions {
  return {
    canMeasure: true,
    denseOverview: false,
    detailMode: true,
    layoutKey: "sizing",
    ...overrides,
  };
}

function lastResize(): { width: number; height: number } {
  const calls = windowMocks.setSize.mock.calls;
  return calls[calls.length - 1][0];
}

function hookResult(result: unknown): { current: { requestLayout: () => void } } {
  return result as { current: { requestLayout: () => void } };
}

describe("useTrayPanelLayout sizing", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    feedbackObserverCallbacks = 0;
    nativeScale = SCALE;
    scaleListeners.clear();
    eventListeners.clear();
    tauriMocks.getWorkAreaRect.mockResolvedValue({ x: 0, y: 0, width: 1280, height: 900 });
    windowMocks.onScaleChanged.mockImplementation(async (handler) => {
      scaleListeners.add(handler);
      return () => {
        scaleListeners.delete(handler);
      };
    });
    mountSurface();
    Object.defineProperty(window, "devicePixelRatio", {
      configurable: true,
      value: SCALE,
    });
    // Win32 uses the native scale in effect when it processes setSize.
    windowMocks.setSize.mockImplementation(
      async (size: { width: number; height: number }) => {
        windowMocks.innerSize.mockResolvedValue({
          width: Math.round(size.width * nativeScale),
          height: Math.round(size.height * nativeScale),
        });
      },
    );
    windowMocks.getCurrentWindow.mockReturnValue({
      setSize: windowMocks.setSize,
      innerSize: windowMocks.innerSize,
      onScaleChanged: windowMocks.onScaleChanged,
    } as never);
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    document.body.innerHTML = "";
  });

  /** Nudge a pass and wait until IT marks the surface with `expectedMarker`
   *  (maxHeight is assigned on every pass → deterministic per-pass signal,
   *  immune to nudge-vs-pass alignment races). Returns nothing; callers assert
   *  setSize/anchor deltas against counts they snapshotted before the nudge. */
  async function nudgePass(
    result: unknown,
    sh: number,
    expectedMarker: string,
  ): Promise<void> {
    const r = hookResult(result);
    const alreadyMarked = surface.style.maxHeight === expectedMarker;
    const revealsAtNudge = tauriMocks.revealTrayPanelWindow.mock.calls.length;
    setScrollHeight(sh);
    r.current.requestLayout();
    await waitFor(
      () =>
        alreadyMarked
          ? expect(
              tauriMocks.revealTrayPanelWindow.mock.calls.length,
            ).toBeGreaterThan(revealsAtNudge)
          : expect(surface.style.maxHeight).toBe(expectedMarker),
      { timeout: 3000 },
    );
  }

  it("refits the same logical width when WebView2 adopts the waking monitor's DPI before the native window", async () => {
    nativeScale = 1;
    vi.stubGlobal("devicePixelRatio", 1);
    setScrollHeight(600);
    const { result, unmount } = renderHook(() => useTrayPanelLayout(hookProps()));
    await waitFor(() => expect(result.current.layoutReady).toBe(true));

    // WebView2 is back at 150%, but Tauri still applies 310 logical px at 100%.
    vi.stubGlobal("devicePixelRatio", 1.5);
    const resizesBeforeWake = windowMocks.setSize.mock.calls.length;
    await nudgePass(result, 600, "584px");
    await waitFor(() => {
      expect(windowMocks.setSize.mock.calls.length).toBeGreaterThan(resizesBeforeWake);
    });
    expect(await windowMocks.innerSize()).toEqual({ width: 310, height: 584 });

    // No content change or new layout request accompanies the native DPI event.
    nativeScale = 1.5;
    act(() => {
      for (const notify of scaleListeners) notify();
    });
    await waitFor(async () => {
      expect(await windowMocks.innerSize()).toEqual({ width: 465, height: 876 });
    });
    expect(lastResize()).toEqual({ width: 310, height: 584 });

    const resizesAfterRecovery = windowMocks.setSize.mock.calls.length;
    await nudgePass(result, 600, "584px");
    expect(windowMocks.setSize).toHaveBeenCalledTimes(resizesAfterRecovery);
    unmount();
    await waitFor(() => expect(scaleListeners.size).toBe(0));
  });

  it("reanchors once when another layout pass supersedes the native scale refit", async () => {
    setScrollHeight(500);
    const { rerender } = renderHook(useTrayPanelLayout, {
      initialProps: hookProps(),
    });
    await waitFor(() => expect(tauriMocks.revealTrayPanelWindow).toHaveBeenCalled());
    windowMocks.setSize.mockClear();
    tauriMocks.reanchorTrayPanel.mockClear();

    vi.useFakeTimers();
    nativeScale = 1.5;
    vi.stubGlobal("devicePixelRatio", nativeScale);
    act(() => {
      for (const notify of scaleListeners) notify();
    });
    // Run the resize timer, leaving the refit waiting for its first frame.
    await act(async () => {
      await vi.advanceTimersToNextTimerAsync();
    });
    expect(windowMocks.setSize).toHaveBeenCalledTimes(1);
    expect(tauriMocks.reanchorTrayPanel).not.toHaveBeenCalled();

    // Switching views restarts the effect but leaves the measured height at 501.
    rerender(hookProps({ detailMode: false }));
    await act(async () => {
      await vi.runAllTimersAsync();
    });
    expect(tauriMocks.reanchorTrayPanel).toHaveBeenCalledTimes(1);

    rerender(hookProps());
    await act(async () => {
      await vi.runAllTimersAsync();
    });
    expect(windowMocks.setSize).toHaveBeenCalledTimes(1);
    expect(tauriMocks.reanchorTrayPanel).toHaveBeenCalledTimes(1);
  });

  it("does not feed measurement style changes back into another auto-fit pass", async () => {
    vi.stubGlobal("ResizeObserver", StyleFeedbackResizeObserver);
    setScrollHeight(1_200);

    const { result } = renderHook(() => useTrayPanelLayout(hookProps()));
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    await waitFor(() => expect(feedbackObserverCallbacks).toBeGreaterThan(0));

    // `layoutReady` can precede one already-queued reveal under a loaded CI runner.
    // Give that initial work time to drain, but fail if it turns into repeated
    // feedback-driven passes. Once drained, the count must remain stable.
    const revealsBeforeSettle =
      tauriMocks.revealTrayPanelWindow.mock.calls.length;
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 1_000));
    });
    const settledRevealCount =
      tauriMocks.revealTrayPanelWindow.mock.calls.length;
    expect(settledRevealCount - revealsBeforeSettle).toBeLessThanOrEqual(1);

    let lastRevealCount = settledRevealCount;
    let stableSince = Date.now();
    await waitFor(
      () => {
        const revealCount =
          tauriMocks.revealTrayPanelWindow.mock.calls.length;
        if (revealCount !== lastRevealCount) {
          lastRevealCount = revealCount;
          stableSince = Date.now();
        }
        expect(revealCount - revealsBeforeSettle).toBeLessThanOrEqual(1);
        expect(Date.now() - stableSince).toBeGreaterThanOrEqual(500);
      },
      { timeout: 3000, interval: 50 },
    );
  });

  it("leaves no measuring overrides behind when style feedback overlaps the first pass", async () => {
    vi.stubGlobal("ResizeObserver", StyleFeedbackResizeObserver);
    setScrollHeight(1_200);
    const html = document.documentElement;
    const body = surface.querySelector<HTMLElement>(".menu-surface__body")!;
    const stack = surface.querySelector<HTMLElement>(".menu-stack")!;

    const { result } = renderHook(() => useTrayPanelLayout(hookProps()));
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    await act(async () => {
      await new Promise((resolve) => window.setTimeout(resolve, 1_000));
    });

    expect(feedbackObserverCallbacks).toBeGreaterThan(0);
    expect(lastResize()).toEqual({ width: 310, height: 704 });
    expect(surface.style.maxHeight).toBe("704px");
    expect(surface.style.minHeight).toBe("");
    expect(surface.style.height).toBe("");
    expect(surface.style.overflow).toBe("");
    expect(body.style.overflow).toBe("");
    expect(body.style.flex).toBe("");
    expect(stack.style.overflow).toBe("");
    expect(document.body.style.overflow).toBe("");
    expect(document.body.style.minHeight).toBe("");
    expect(html.style.overflow).toBe("");
  });

  it("commits stable small changes, locks the reporter pair on the larger member, tracks retained height in the DOM", async () => {
    setScrollHeight(538); // → 539 logical → 674 physical
    const { result } = renderHook(() => useTrayPanelLayout(hookProps()));
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    expect(
      windowMocks.setSize.mock.calls.some(
        (call) => (call[0] as { height: number }).height === 539,
      ),
    ).toBe(true);

    // (1) Stable one-way +5-physical change COMMITS (no blanket deadband).
    await nudgePass(result, 542, "543px"); // → 543 → 679 phys
    expect(lastResize()).toEqual({ width: 310, height: 543 });
    expect(surface.style.maxHeight).toBe("543px");

    // (2) Reporter-class alternation: one commit to 549 (686 phys), then the
    // 543↔549 pair (679↔686 phys, span 7) is detected on the flip-down.
    await nudgePass(result, 548, "549px"); // → 549 → 686 phys
    expect(lastResize()).toEqual({ width: 310, height: 549 });
    expect(surface.style.maxHeight).toBe("549px");
    const lockedResizes = windowMocks.setSize.mock.calls.length;
    const lockedAnchors = tauriMocks.reanchorTrayPanel.mock.calls.length;

    await nudgePass(result, 542, "549px");
    expect(windowMocks.setSize.mock.calls.length).toBe(lockedResizes);
    expect(tauriMocks.reanchorTrayPanel.mock.calls.length).toBe(lockedAnchors);
    expect(surface.style.maxHeight).toBe("549px");

    // (3) Repeated flips stay suppressed; surface stays at the retained 549.
    await nudgePass(result, 548, "549px");
    await nudgePass(result, 542, "549px");
    expect(windowMocks.setSize.mock.calls.length).toBe(lockedResizes);
    expect(tauriMocks.reanchorTrayPanel.mock.calls.length).toBe(lockedAnchors);
    expect(surface.style.maxHeight).toBe("549px");
    // Retained window (549 logical) fully contains BOTH measured sides
    // (543 and 549 candidates) — no clipping by construction.
    expect(lastResize()).toEqual({ width: 310, height: 549 });

    // (4) Real growth outside the pair clears the lock and commits once.
    await nudgePass(result, 703, "704px"); // → 704 → 880 phys
    expect(lastResize()).toEqual({ width: 310, height: 704 });
    expect(surface.style.maxHeight).toBe("704px");

    // Real shrink commits once.
    await nudgePass(result, 413, "420px"); // → clamp 420 → 525 phys
    expect(lastResize()).toEqual({ width: 310, height: 420 });
    expect(surface.style.maxHeight).toBe("420px");

    // (5) No blanket absorption: a stable 1-physical-px change still commits.
    await nudgePass(result, 420, "421px"); // → 421 → 526 phys
    expect(lastResize()).toEqual({ width: 310, height: 421 });
    expect(surface.style.maxHeight).toBe("421px");
  }, 30_000); // 8 bounded 3s settling passes + 3s readiness can exceed Vitest's 5s default.

  it("reconciles to the applied physical frame after an OS snap (no churn, no cycle)", async () => {
    // Deliberate 5-physical snap: requesting 539 logical (→674 phys) yields an
    // innerSize readback of 669.
    windowMocks.setSize.mockImplementation(
      async (size: { width: number; height: number }) => {
        windowMocks.innerSize.mockResolvedValue({
          width: Math.round(size.width * SCALE),
          height: size.height === 539 ? 669 : Math.round(size.height * SCALE),
        });
      },
    );

    setScrollHeight(538); // → 539 target (674 phys requested) → applied 669
    const { result } = renderHook(() => useTrayPanelLayout(hookProps()));
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    expect(
      windowMocks.setSize.mock.calls.some(
        (call) => (call[0] as { height: number }).height === 539,
      ),
    ).toBe(true);
    const snappedResizes = windowMocks.setSize.mock.calls.length;
    const snappedAnchors = tauriMocks.reanchorTrayPanel.mock.calls.length;

    // Candidate 535 (→669 phys) equals the APPLIED frame while the recorded
    // target says 674: suppress (no setSize/reanchor), adopt the candidate.
    // The prior frame is 420 (525 phys), 144 px away from 669 — the A↔B
    // detector cannot fire here.
    await nudgePass(result, 534, "535px"); // → 535 → 669 phys
    expect(windowMocks.setSize.mock.calls.length).toBe(snappedResizes);
    expect(tauriMocks.reanchorTrayPanel.mock.calls.length).toBe(snappedAnchors);
    expect(surface.style.maxHeight).toBe("535px");

    // Identical next pass: now exact same-frame stable — still zero churn.
    await nudgePass(result, 534, "535px");
    expect(windowMocks.setSize.mock.calls.length).toBe(snappedResizes);
    expect(tauriMocks.reanchorTrayPanel.mock.calls.length).toBe(snappedAnchors);
    expect(surface.style.maxHeight).toBe("535px");

    // Recovery: a real +5-physical change from the reconciled frame commits.
    await nudgePass(result, 538, "539px"); // → 539 → 674 phys
    expect(lastResize()).toEqual({ width: 310, height: 539 });
    expect(surface.style.maxHeight).toBe("539px");
  });

  it("sizes the window at 310 px times the Panel scale and leaves the spare height above the footer out", async () => {
    const body = surface.querySelector<HTMLElement>(".menu-surface__body")!;
    const footer = surface.querySelector<HTMLElement>(".menu-surface__footer")!;
    surface.getBoundingClientRect = () =>
      ({ top: 0, bottom: 800, height: 800 }) as DOMRect;
    body.getBoundingClientRect = () =>
      ({ top: 0, bottom: 400, height: 400 }) as DOMRect;
    footer.getBoundingClientRect = () =>
      ({ top: 601, bottom: 799, height: 198 }) as DOMRect;
    setScrollHeight(532);

    const { result } = renderHook(() =>
      useTrayPanelLayout(hookProps({ detailMode: false, zoom: 1.5 })),
    );
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });

    // A follow-up pass can lift the cap while it measures; wait for it to settle.
    await waitFor(() => expect(surface.style.maxHeight).toBe("400px"), {
      timeout: 3000,
    });
    expect(windowMocks.setSize.mock.calls[0][0]).toEqual({ width: 465, height: 200 });
    expect(lastResize()).toEqual({ width: 465, height: 600 });
  });

  it("fits the minimal Overview below the usual minimum height", async () => {
    setScrollHeight(130);
    const { result, rerender } = renderHook(useTrayPanelLayout, {
      initialProps: hookProps({ detailMode: false, minimalOverview: true }),
    });
    await waitFor(() => expect(result.current.layoutReady).toBe(true), { timeout: 3000 });
    await waitFor(() => expect(surface.style.maxHeight).toBe("131px"), { timeout: 3000 });
    expect(lastResize()).toEqual({ width: 310, height: 131 });

    // Another layout brings the usual minimum back without a new layout request.
    rerender(hookProps({ detailMode: false }));
    await waitFor(() => expect(lastResize()).toEqual({ width: 310, height: 200 }), {
      timeout: 3000,
    });
  });

  it("caps the height in logical px on a scaled monitor", async () => {
    tauriMocks.getWorkAreaRect.mockResolvedValue({ x: 0, y: 0, width: 1920, height: 1080 });
    setScrollHeight(1_200);
    const { result } = renderHook(() => useTrayPanelLayout(hookProps()));
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    await waitFor(() => expect(surface.style.maxHeight).toBe("848px"), {
      timeout: 3000,
    });
    expect(lastResize()).toEqual({ width: 310, height: 848 });
  });

  it("refits the height cap when the panel is shown on a taller monitor", async () => {
    tauriMocks.getWorkAreaRect.mockResolvedValue({ x: 0, y: 0, width: 1920, height: 1080 });
    setScrollHeight(1_200);
    const { result } = renderHook(() => useTrayPanelLayout(hookProps()));
    await waitFor(() => expect(surface.style.maxHeight).toBe("848px"), {
      timeout: 3000,
    });
    // Same scale, same content: only the monitor under the panel changes.
    tauriMocks.getWorkAreaRect.mockResolvedValue({ x: 0, y: 0, width: 2560, height: 1440 });
    await waitFor(() => expect(eventListeners.has("tray-panel-shown")).toBe(true));
    act(() => eventListeners.get("tray-panel-shown")!());
    await waitFor(() => expect(surface.style.maxHeight).toBe("920px"), {
      timeout: 3000,
    });
    expect(lastResize()).toEqual({ width: 310, height: 920 });
    expect(result.current.layoutReady).toBe(true);
  });

  it("lets the dense overview minimum yield to a short screen", async () => {
    tauriMocks.getWorkAreaRect.mockResolvedValue({ x: 0, y: 0, width: 1920, height: 1080 });
    nativeScale = 1.5;
    vi.stubGlobal("devicePixelRatio", 1.5);
    setScrollHeight(1_200);
    const { result } = renderHook(() =>
      useTrayPanelLayout(hookProps({ denseOverview: true, detailMode: false })),
    );
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    await waitFor(() => expect(surface.style.maxHeight).toBe("704px"), {
      timeout: 3000,
    });
    const heights = windowMocks.setSize.mock.calls.map(
      (call) => (call[0] as { height: number }).height,
    );
    expect(Math.max(...heights)).toBe(704);
  });

  it("keeps the tallest height while open", async () => {
    setScrollHeight(600);
    const { result } = renderHook(() =>
      useTrayPanelLayout(hookProps({ keepHeight: true })),
    );
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    await nudgePass(result, 600, "601px");
    const resizesAfterTall = windowMocks.setSize.mock.calls.length;
    await nudgePass(result, 500, "601px");
    expect(surface.style.maxHeight).toBe("601px");
    expect(windowMocks.setSize.mock.calls.length).toBe(resizesAfterTall);
    await nudgePass(result, 650, "651px");
    expect(lastResize()).toEqual({ width: 310, height: 651 });
  });

  it("never holds a height above the work-area cap", async () => {
    setScrollHeight(1_200);
    const { result } = renderHook(() =>
      useTrayPanelLayout(hookProps({ keepHeight: true })),
    );
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    await nudgePass(result, 1_200, "704px");
    tauriMocks.getWorkAreaRect.mockResolvedValue({
      x: 0,
      y: 0,
      width: 1280,
      height: 750,
    });
    await nudgePass(result, 500, "584px");
  });

  it("refits when hidden and holds again after it is shown", async () => {
    setScrollHeight(600);
    const { result } = renderHook(() =>
      useTrayPanelLayout(hookProps({ keepHeight: true })),
    );
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    await nudgePass(result, 600, "601px");
    setScrollHeight(500);
    act(() => eventListeners.get("tray-panel-hidden")!());
    await waitFor(() => expect(surface.style.maxHeight).toBe("501px"), {
      timeout: 3000,
    });
    await nudgePass(result, 480, "481px");
    act(() => eventListeners.get("tray-panel-shown")!());
    await nudgePass(result, 600, "601px");
    await nudgePass(result, 500, "601px");
  });

  it("fits again as soon as the setting is turned off", async () => {
    setScrollHeight(600);
    const { result, rerender } = renderHook(useTrayPanelLayout, {
      initialProps: hookProps({ keepHeight: true }),
    });
    await waitFor(() => expect(result.current.layoutReady).toBe(true), {
      timeout: 3000,
    });
    await nudgePass(result, 600, "601px");
    await nudgePass(result, 500, "601px");
    rerender(hookProps({ keepHeight: false }));
    await waitFor(() => expect(surface.style.maxHeight).toBe("501px"), {
      timeout: 3000,
    });
  });

  it("ignores layout requests that arrive after unmount", () => {
    const { result, unmount } = renderHook(() =>
      useTrayPanelLayout(hookProps({ canMeasure: false })),
    );
    const { requestLayout } = hookResult(result).current;
    unmount();

    const setTimeoutSpy = vi.spyOn(window, "setTimeout");
    try {
      requestLayout();
      expect(setTimeoutSpy).not.toHaveBeenCalled();
    } finally {
      setTimeoutSpy.mockRestore();
    }
  });
});
