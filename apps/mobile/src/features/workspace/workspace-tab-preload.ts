// Cancellable, idempotent idle module warmup helper for workspace tabs (same-unit, zero layer edges).
type IdleHandle = number;
type IdleRequest = (run: () => void) => IdleHandle;
type IdleCancel = (handle: IdleHandle) => void;

const preloadedTabs = new Set<string>();
const scheduledTabs = new Set<string>();

export function scheduleWorkspaceTabPreload(
  tab: string,
  preload: () => void,
  requestIdle: IdleRequest | null = typeof requestIdleCallback === "function"
    ? (run) => requestIdleCallback(run)
    : null,
  cancelIdle: IdleCancel | null = typeof cancelIdleCallback === "function"
    ? (handle) => cancelIdleCallback(handle)
    : null,
): () => void {
  if (requestIdle === null) return () => {};
  if (preloadedTabs.has(tab) || scheduledTabs.has(tab)) return () => {};
  scheduledTabs.add(tab);
  let active = true;
  const handle = requestIdle(() => {
    if (!active) return;
    scheduledTabs.delete(tab);
    if (preloadedTabs.has(tab)) return;
    preloadedTabs.add(tab);
    try {
      preload();
    } catch {
      // Metro retains module load errors and rethrows inside the tab's error boundary.
    }
  });
  return () => {
    if (!active) return;
    active = false;
    scheduledTabs.delete(tab);
    cancelIdle?.(handle);
  };
}

/** Test seam: clears scheduled and completed workspace tab preloads. */
export function resetWorkspaceTabPreloadsForTests(): void {
  preloadedTabs.clear();
  scheduledTabs.clear();
}
