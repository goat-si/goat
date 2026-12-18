import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";

export interface LibraryThreadTallies {
  /** Newest thread update per environment, in epoch ms. */
  readonly latestActivity: ReadonlyMap<string, number>;
  /** Threads neither archived nor deleted, by `environmentId:projectId`. */
  readonly activeByProject: ReadonlyMap<string, number>;
}

const tallies = new WeakMap<ReadonlyArray<EnvironmentThreadShell>, LibraryThreadTallies>();

/** One pass over the thread list per list identity: Library rendered once per project before, each a full scan. */
export function libraryThreadTallies(threads: ReadonlyArray<EnvironmentThreadShell>): LibraryThreadTallies {
  const cached = tallies.get(threads);
  if (cached) return cached;
  const latestActivity = new Map<string, number>();
  const activeByProject = new Map<string, number>();
  for (const thread of threads) {
    const timestamp = Date.parse(thread.updatedAt);
    if (Number.isFinite(timestamp)) {
      latestActivity.set(thread.environmentId, Math.max(latestActivity.get(thread.environmentId) ?? 0, timestamp));
    }
    if (thread.deletedAt === null && thread.archivedAt === null) {
      const key = `${thread.environmentId}:${thread.projectId}`;
      activeByProject.set(key, (activeByProject.get(key) ?? 0) + 1);
    }
  }
  const result = { latestActivity, activeByProject };
  tallies.set(threads, result);
  return result;
}
