// Pull request refresh revisions (C-3b feed, C-4 forge port): shared by the forge port and the PR state seam.
// watchPullRequestRefreshRevision calls onMove each time the host's refresh epoch moves; OwedRefreshes is v1
// client-runtime prMethods.ts refreshStates/takeRefresh/restoreRefresh (each reference refreshes once per move).
import type { HostClient } from "../../../../host/client.ts";

/**
 * Calls `onMove` each time the host's pull request refresh revision moves after the first value this watch saw. The
 * client holds one feed subscription however many watches there are, and only while the host advertises it
 * (host_status.threadPrTracking); a host without it never calls `onMove`.
 */
export function watchPullRequestRefreshRevision(
  client: Pick<HostClient, "watchPullRequestRefreshes"> | null | undefined,
  onMove: () => void,
): () => void {
  if (!client || typeof client.watchPullRequestRefreshes !== "function") return () => {};
  let seen: number | null = null;
  return client.watchPullRequestRefreshes((feed) => {
    if (seen === null || feed.revision < seen) {
      // The first value, or a feed that started again after its last watch ended: where the host is, not a refresh.
      seen = feed.revision;
      return;
    }
    if (feed.revision === seen) return;
    seen = feed.revision;
    onMove();
  });
}

const MAX_REFRESH_KEYS = 512;

/** After `oweAll`, the first `take(key)` of each key answers true once (v1 prMethods.ts takeRefresh). */
export class OwedRefreshes {
  private state: { all: boolean; keys: Set<string> } | null = null;

  oweAll(): void {
    this.state = { all: true, keys: new Set() };
  }

  clear(): void {
    this.state = null;
  }

  take(key: string): boolean {
    const state = this.state;
    if (!state) return false;
    if (!state.all) return state.keys.delete(key);
    if (state.keys.has(key)) return false;
    // A full memory ends the refresh-everything request; clearing it would refresh every reference again.
    if (state.keys.size >= MAX_REFRESH_KEYS) this.state = null;
    else state.keys.add(key);
    return true;
  }

  /** A refreshing read failed: the key still owes its refresh. */
  restore(key: string): void {
    const state = this.state;
    if (!state) this.state = { all: false, keys: new Set([key]) };
    else if (state.all) state.keys.delete(key);
    else state.keys.add(key);
  }
}
