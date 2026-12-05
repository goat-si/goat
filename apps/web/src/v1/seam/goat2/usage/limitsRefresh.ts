// Lifted from GOAT 1 packages/client-runtime/src/state/usage.ts:76-105 @ 916b5ccc1b2 (refreshUsageLimits): opening
// Usage › Remaining checks limits automatically, at most once per 5 minutes per machine, including after a failed
// check; a manual refresh joins one already running (v1 docs/user/usage.md:158). GOAT 2 keys it by the host it asks.
const LIMITS_AUTO_REFRESH_MS = 5 * 60_000;
const limitsRefreshAfter = new Map<string, number>();
const limitsRefreshes = new Map<string, Promise<unknown>>();

export async function refreshUsageLimits<A>(
  hostKey: string,
  refresh: () => Promise<A>,
  automatic = false,
): Promise<A | undefined> {
  const pending = limitsRefreshes.get(hostKey);
  if (pending !== undefined) return automatic ? undefined : ((await pending) as A);
  const refreshAfter = limitsRefreshAfter.get(hostKey) ?? 0;
  if (automatic && Date.now() < refreshAfter) return undefined;
  const current = Promise.resolve()
    .then(refresh)
    .finally(() => {
      limitsRefreshes.delete(hostKey);
      limitsRefreshAfter.set(hostKey, Date.now() + LIMITS_AUTO_REFRESH_MS);
    });
  limitsRefreshes.set(hostKey, current);
  return await current;
}

/** Tests: forget every gate so each screen test starts as a fresh app. */
export function resetUsageLimitsRefreshForTests(): void {
  limitsRefreshAfter.clear();
  limitsRefreshes.clear();
}
