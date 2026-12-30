// Re-reads one provider when the person comes back from the browser (window focus or visibility, signInReconcile.ts):
// only an instance this window started signing in recently, that is not signed in yet and that no running flow covers
// (the host pushes a running flow's phases itself), at most once every few seconds.
import { useEffect, useEffectEvent } from "react";
import { registerSignInReconciler } from "../auth/signInReconcile.ts";

const RECENT_MS = 10 * 60_000;
const MIN_GAP_MS = 3_000;
export const MAX_RECONCILE_ENTRIES = 128;
const startedAt = new Map<string, number>();
const lastRefresh = new Map<string, number>();

function pruneTimestampMap(map: Map<string, number>, now: number): void {
  for (const [key, at] of map) {
    if (now - at >= RECENT_MS) map.delete(key);
  }
  while (map.size > MAX_RECONCILE_ENTRIES) {
    const oldest = map.keys().next().value;
    if (oldest === undefined) break;
    map.delete(oldest);
  }
}

/** This window started a sign-in for the instance (its return from the browser is worth a re-read). */
export function markProviderSignInStarted(instanceId: string, now = Date.now()): void {
  startedAt.delete(instanceId);
  startedAt.set(instanceId, now);
  pruneTimestampMap(startedAt, now);
}

export function useProviderSignInReconcile(
  instanceId: string,
  state: { readonly signedIn: boolean; readonly blocked: boolean; readonly refresh: () => Promise<unknown> },
): void {
  const reconcile = useEffectEvent(async () => {
    if (state.blocked) return;
    const now = Date.now();
    if (now - (lastRefresh.get(instanceId) ?? 0) < MIN_GAP_MS) return;
    lastRefresh.delete(instanceId);
    lastRefresh.set(instanceId, now);
    pruneTimestampMap(lastRefresh, now);
    await state.refresh();
  });
  const pending = useEffectEvent(() => {
    const at = startedAt.get(instanceId);
    if (at === undefined) return false;
    if (Date.now() - at >= RECENT_MS) {
      startedAt.delete(instanceId);
      return false;
    }
    return !state.signedIn && !state.blocked;
  });
  // oxlint-disable-next-line goat/react-effect-budget -- reconcile recent sign-ins on browser return
  useEffect(() => registerSignInReconciler("provider", reconcile, pending), [instanceId]);
}
