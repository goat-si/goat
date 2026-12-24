// Tells the page that the attached goat2-host is older than the one this app ships: which versions, whether its
// replacement waits for idle, and how many runs keep it waiting. The runs are polled only while that is so.
import type { RunningWorkPort } from "./desktopUpdatesHelpers.ts";
import type { DesktopHostCoreState } from "./updateMachine.ts";

export interface HostCoreSource {
  /** The attached host while it is an older release than the shipped one; null otherwise. */
  stale(): { readonly running: string; readonly shipped: string; readonly replaceQueued: boolean } | null;
}

const display = (release: string): string => release.replace(/^goat2-/u, "");

export function createHostCoreStatus(options: {
  readonly source: HostCoreSource;
  readonly runningWork: RunningWorkPort;
  readonly publish: (state: DesktopHostCoreState | null) => void;
}): { refresh(): void; dispose(): void } {
  const { source, runningWork, publish } = options;
  let stopWork: (() => void) | null = null;
  let disposed = false;
  const report = (): void => {
    const stale = source.stale();
    publish(stale === null ? null : {
      runningVersion: display(stale.running),
      shippedVersion: display(stale.shipped),
      replaceQueued: stale.replaceQueued,
      busyThreads: runningWork.reportedCount?.() ?? null,
    });
  };
  const refresh = (): void => {
    if (disposed) return;
    const stale = source.stale() !== null;
    if (stale && stopWork === null) stopWork = runningWork.subscribe(report);
    else if (!stale && stopWork !== null) { stopWork(); stopWork = null; }
    report();
  };
  refresh();
  return {
    refresh,
    dispose: () => { disposed = true; stopWork?.(); stopWork = null; },
  };
}
