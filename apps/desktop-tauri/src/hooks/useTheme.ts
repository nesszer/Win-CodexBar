import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getSystemTheme } from "../lib/tauri";
import type { EventName } from "../types/generated/bridgeNames";
import type { ThemePreference } from "../types/bridge";

export type ResolvedTheme = "light" | "dark";

const MEDIA_QUERY = "(prefers-color-scheme: light)";
/** How often a visible Settings window re-reads the Windows theme. */
const SYSTEM_THEME_POLL_MS = 30_000;
/**
 * How long `useResolvedTheme` waits for its first Windows read before it
 * falls back to dark, the theme the shell reports when it cannot read the OS.
 * The read is a registry lookup that answers in a few milliseconds, so this
 * only ends a bridge that hangs, which would otherwise keep the tray panel
 * hidden for good. It is long on purpose: a shorter one could show dark and
 * then flip to a slow Light answer.
 */
export const SYSTEM_THEME_FIRST_READ_TIMEOUT_MS = 1_500;

function prefersLight(): boolean {
  if (typeof window === "undefined" || !window.matchMedia) {
    return false;
  }
  return window.matchMedia(MEDIA_QUERY).matches;
}

/** True inside the Tauri shell. The browser proof's `mockIPC` sets the same global. */
function hasTauriBridge(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function resolveTheme(
  preference: ThemePreference,
  systemLight: boolean = prefersLight(),
): ResolvedTheme {
  if (preference === "light") return "light";
  if (preference === "dark") return "dark";
  return systemLight ? "light" : "dark";
}

function apply(theme: ResolvedTheme) {
  if (typeof document === "undefined") return;
  document.documentElement.dataset.theme = theme;
  document.documentElement.style.colorScheme = theme;
}

/**
 * Follows the Windows app theme read through the shell and hands every answer
 * to `onTheme`. Every native window is pinned Dark, so the webview's media
 * query can't report the OS setting. The shell is re-asked on focus, when the
 * page becomes visible, on settings changes, and every `pollMs` while the page
 * is visible, and on `refreshEvent` from the shell when given. No
 * theme-change event is used: the pinned theme may suppress one. A failed or
 * malformed read calls `onError` instead.
 */
function followWindowsTheme(
  onTheme: (theme: ResolvedTheme) => void,
  pollMs: number = SYSTEM_THEME_POLL_MS,
  onError?: () => void,
  refreshEvent?: EventName,
): () => void {
  let cancelled = false;
  // Reads can overlap (focus during a poll); only the latest one may apply.
  let latestRequest = 0;
  const sync = () => {
    const request = ++latestRequest;
    const isLatest = () => !cancelled && request === latestRequest;
    // A bridge that throws synchronously still lands in the catch below.
    new Promise<unknown>((resolve) => resolve(getSystemTheme()))
      .then((theme) => {
        if (!isLatest()) return;
        if (theme === "light" || theme === "dark") onTheme(theme);
        else onError?.();
      })
      .catch(() => {
        if (isLatest()) onError?.();
      });
  };
  sync();

  const timer = window.setInterval(() => {
    if (document.visibilityState === "visible") sync();
  }, pollMs);
  window.addEventListener("focus", sync);
  document.addEventListener("visibilitychange", sync);
  window.addEventListener("codexbar:settings-updated", sync);
  let unlistenShell: (() => void) | undefined;
  if (refreshEvent && hasTauriBridge()) {
    listen(refreshEvent, sync)
      .then((unlisten) => {
        if (cancelled) unlisten();
        else unlistenShell = unlisten;
      })
      .catch(() => {});
  }

  return () => {
    cancelled = true;
    unlistenShell?.();
    window.clearInterval(timer);
    window.removeEventListener("focus", sync);
    document.removeEventListener("visibilitychange", sync);
    window.removeEventListener("codexbar:settings-updated", sync);
  };
}

export interface UseThemeOptions {
  /**
   * Follow the Windows app theme when the preference is `auto`. Only the
   * Settings surface sets this for the page theme; other windows keep the
   * media query, which reads dark on every pinned window. The tray panel
   * resolves its own wrapper theme with `useResolvedTheme`.
   */
  followSystem?: boolean;
}

/**
 * Applies the user's theme preference at runtime.
 *
 * When `preference === "auto"`, the UI follows the OS: the Windows app-theme
 * setting when `followSystem` is set under Tauri, otherwise the
 * `prefers-color-scheme` media query. Explicit "light"/"dark" overrides detach
 * from both.
 */
export function useTheme(preference: ThemePreference, options: UseThemeOptions = {}): void {
  const followSystem = options.followSystem === true;

  useEffect(() => {
    if (preference === "auto" && followSystem && hasTauriBridge()) {
      return followWindowsTheme(apply);
    }

    apply(resolveTheme(preference));

    if (preference !== "auto" || typeof window === "undefined" || !window.matchMedia) {
      return;
    }

    const mq = window.matchMedia(MEDIA_QUERY);
    const handle = (event: MediaQueryListEvent) => apply(event.matches ? "light" : "dark");

    if (typeof mq.addEventListener === "function") {
      mq.addEventListener("change", handle);
      return () => mq.removeEventListener("change", handle);
    }
    // Safari < 14 fallback.
    mq.addListener(handle);
    return () => mq.removeListener(handle);
  }, [preference, followSystem]);
}

export interface UseResolvedThemeOptions {
  /** How often a visible window re-reads the Windows theme under `auto`. */
  pollMs?: number;
  /** A shell event that also triggers a re-read, e.g. the tray panel being shown. */
  refreshEvent?: EventName;
}

/**
 * Resolves a theme preference to the theme a surface should render, without
 * touching the page. Explicit `light` and `dark` resolve at once. `auto`
 * follows the Windows app theme read through the shell, the same way Settings
 * does, and stays `null` until the first read answers, so a caller can hold
 * its first paint until the theme is known. Leaving `auto` drops the answer,
 * so coming back to it waits for a fresh read instead of showing a stale one.
 * A failed read, or none within SYSTEM_THEME_FIRST_READ_TIMEOUT_MS, falls
 * back to dark; a later failure keeps the last answer.
 */
export function useResolvedTheme(
  preference: ThemePreference,
  options: UseResolvedThemeOptions = {},
): ResolvedTheme | null {
  const pollMs = options.pollMs ?? SYSTEM_THEME_POLL_MS;
  const refreshEvent = options.refreshEvent;
  const [systemTheme, setSystemTheme] = useState<ResolvedTheme | null>(null);

  useEffect(() => {
    if (preference !== "auto") return;
    const fallBack = () => setSystemTheme((current) => current ?? "dark");
    const timeout = window.setTimeout(fallBack, SYSTEM_THEME_FIRST_READ_TIMEOUT_MS);
    const stop = followWindowsTheme(
      (theme) => {
        window.clearTimeout(timeout);
        setSystemTheme(theme);
      },
      pollMs,
      fallBack,
      refreshEvent,
    );
    return () => {
      window.clearTimeout(timeout);
      stop();
      setSystemTheme(null);
    };
  }, [preference, pollMs, refreshEvent]);

  if (preference !== "auto") return resolveTheme(preference);
  return systemTheme === null ? null : resolveTheme(preference, systemTheme === "light");
}
