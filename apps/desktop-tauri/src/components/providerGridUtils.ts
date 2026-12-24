import type { ProviderUsageSnapshot } from "../types/bridge";

export function prioritizeProviders(
  providers: ProviderUsageSnapshot[],
  selectedProviderId: string | null,
): ProviderUsageSnapshot[] {
  if (!selectedProviderId) return providers;
  const selectedIndex = providers.findIndex((provider) => provider.providerId === selectedProviderId);
  if (selectedIndex < 0 || selectedIndex < 18) return providers;
  const selected = providers[selectedIndex];
  return [selected, ...providers.slice(0, selectedIndex), ...providers.slice(selectedIndex + 1)];
}

const WEEK_MINUTES = 7 * 24 * 60;

type Lane = ProviderUsageSnapshot["primary"];

/**
 * The provider's real 7-day lane (the most used one), or null. Only the core
 * primary and secondary lanes are read: tertiary and extra lanes are
 * model-scoped carve-outs on some providers (macOS drops Claude's for the same
 * reason), so they stay on the card.
 */
export function weeklyLane(provider: ProviderUsageSnapshot): Lane | null {
  const weekly = [provider.primary, provider.secondary].filter(
    (window): window is Lane => window?.windowMinutes === WEEK_MINUTES,
  );
  return weekly.reduce<Lane | null>(
    (most, window) => (most === null || window.usedPercent > most.usedPercent ? window : most),
    null,
  );
}

/**
 * A balance-only provider whose headline is only a binary availability flag
 * (no window length or reset, 0% or 100% used, no other lanes) has no quota
 * percentage, matching macOS `IconRemainingResolver.usesNeutralGlyph`.
 */
function hidesSwitcherMeter(provider: ProviderUsageSnapshot): boolean {
  const balanceText = provider.balanceText?.trim();
  const primary = provider.primary;
  return (
    Boolean(balanceText) &&
    primary.windowMinutes == null &&
    primary.resetsAt == null &&
    (primary.usedPercent <= 0 || primary.usedPercent >= 100) &&
    provider.secondary == null &&
    provider.tertiary == null &&
    provider.extraRateWindows.length === 0
  );
}

/**
 * The lane the switcher's progress track shows. Like macOS
 * `UsageSnapshot.switcherWeeklyWindow`, it prefers the weekly lane because the
 * row is labelled "Weekly progress", and falls back to the primary lane.
 * `null` means no track is drawn (a balance-only provider's binary flag).
 */
export function switcherWeeklyPercent(
  provider: ProviderUsageSnapshot,
  showAsUsed: boolean,
): number | null {
  if (hidesSwitcherMeter(provider)) return null;
  const lane = weeklyLane(provider) ?? provider.primary;
  const pct = showAsUsed ? lane.usedPercent : lane.remainingPercent;
  return Math.max(0, Math.min(100, pct));
}
