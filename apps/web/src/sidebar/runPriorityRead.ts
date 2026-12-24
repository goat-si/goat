// Runs Priority's Mark all read and Clear read: rows leave at once, their threads are marked in one call, and the rows
// of the threads that could not be marked come back.
import type { EnvironmentThreadShell } from "@goat2/client/runtime/state/models";
import { markPriorityRead, type ThreadPriorityReadPlan } from "@goat2/client/runtime/state/threadListPriority";

export interface PriorityReadList {
  /** Rows released by reads that have not settled yet, with how many plans released each. */
  readonly releasingKeys: Map<string, number>;
  readonly releasedKeys: Set<string>;
  /** The Priority ranks of the rows as the list shows them now. */
  readonly ranks: () => ReadonlyMap<string, unknown> | undefined;
  readonly keyOf: (thread: EnvironmentThreadShell) => string;
  readonly storeKeyOf: (thread: EnvironmentThreadShell) => string;
  readonly takePendingCards: () => void;
  /** Places every row again. */
  readonly redraw: () => void;
  readonly markThreadsRead: (storeKeys: readonly string[]) => Promise<ReadonlySet<string>>;
}

/** `held`: the reads of threads the host held back, answering with the rows that must come back. */
export function runPriorityRead(plan: ThreadPriorityReadPlan<EnvironmentThreadShell>, list: PriorityReadList, held?: Promise<readonly string[]>): void {
  const { releasingKeys, releasedKeys } = list;
  for (const key of plan.releaseKeys) releasingKeys.set(key, (releasingKeys.get(key) ?? 0) + 1);
  const restore = (keys: readonly string[]) => {
    list.takePendingCards();
    for (const key of keys) releasedKeys.delete(key);
    list.redraw();
  };
  const reads = markPriorityRead({
    plan,
    release: (keys) => {
      list.takePendingCards();
      for (const key of keys) releasedKeys.add(key);
      list.redraw();
    },
    restore,
    markRead: async (threads) => {
      const byStoreKey = new Map(threads.map((thread) => [list.storeKeyOf(thread), thread]));
      const failed = await list.markThreadsRead([...byStoreKey.keys()]);
      return [...byStoreKey].flatMap(([key, thread]) => (failed.has(key) ? [thread] : []));
    },
  });
  void Promise.all([reads, held?.then((rows) => { if (rows.length > 0) restore(rows); })]).finally(() => {
    list.takePendingCards();
    for (const key of plan.releaseKeys) {
      const others = (releasingKeys.get(key) ?? 1) - 1;
      if (others > 0) releasingKeys.set(key, others); else releasingKeys.delete(key);
    }
    // A released row that ranks again (a new answer meanwhile) may be held again from now on. It is listed already, so
    // the list needs no new pass.
    const ranks = list.ranks();
    for (const key of plan.releaseKeys) if (!releasingKeys.has(key) && ranks?.has(key)) releasedKeys.delete(key);
  });
}
