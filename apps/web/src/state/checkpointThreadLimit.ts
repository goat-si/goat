// The bound on what checkpointRollback.ts keeps per thread.

/** Threads whose checkpoint list, refresh counter and dismissed Undo strip are kept; one on screen is kept past it. */
export const MAX_CHECKPOINT_THREADS = 32;
const shownThreads = new Map<string, number>();

/** Marks a thread as on screen until the returned function runs. */
export function holdShownThread(threadId: string): () => void {
  shownThreads.set(threadId, (shownThreads.get(threadId) ?? 0) + 1);
  return () => {
    const left = (shownThreads.get(threadId) ?? 1) - 1;
    if (left > 0) shownThreads.set(threadId, left);
    else shownThreads.delete(threadId);
  };
}

/** record without the threads off screen; the same object when there are none. */
export function onlyShownThreads<T>(record: Readonly<Record<string, T>>): Readonly<Record<string, T>> {
  const entries = Object.entries(record);
  const shown = entries.filter(([threadId]) => shownThreads.has(threadId));
  return shown.length === entries.length ? record : Object.fromEntries(shown);
}

/** record with threadId as its newest entry, and the oldest ones past the limit dropped. */
export function withNewestThread<T>(record: Readonly<Record<string, T>>, threadId: string, value: T): Record<string, T> {
  const next: Record<string, T> = { ...record };
  delete next[threadId];
  let over = Object.keys(next).length + 1 - MAX_CHECKPOINT_THREADS;
  for (const id of Object.keys(next)) {
    if (over <= 0) break;
    if (shownThreads.has(id)) continue;
    delete next[id];
    over -= 1;
  }
  next[threadId] = value;
  return next;
}

/** The highest counter dropped so far. A dropped thread counts on from here, so no counter it had is used twice. */
let droppedEpoch = 0;

export function resetDroppedEpochs(): void {
  droppedEpoch = 0;
}

/** The refresh counters with threadId's one higher. */
export function withNextEpoch(epochs: Readonly<Record<string, number>>, threadId: string): Record<string, number> {
  const next = withNewestThread(epochs, threadId, (epochs[threadId] ?? droppedEpoch) + 1);
  for (const [id, epoch] of Object.entries(epochs)) if (!(id in next)) droppedEpoch = Math.max(droppedEpoch, epoch);
  return next;
}
