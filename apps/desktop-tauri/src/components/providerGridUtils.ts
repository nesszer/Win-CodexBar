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
 * The lane the switcher's progress track shows. Like macOS
 * `UsageSnapshot.switcherWeeklyWindow`, it prefers the weekly lane because the
 * row is labelled "Weekly progress", and falls back to the primary lane.
 */
export function switcherWeeklyPercent(provider: ProviderUsageSnapshot, showAsUsed: boolean): number {
  const lane = weeklyLane(provider) ?? provider.primary;
  const pct = showAsUsed ? lane.usedPercent : lane.remainingPercent;
  return Math.max(0, Math.min(100, pct));
}
