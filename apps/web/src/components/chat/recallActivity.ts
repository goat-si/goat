// Adapter for recall lifecycle notifications. No host frame emits these yet.
export type RecallActivity = { readonly status: "running" } | { readonly status: "finished"; readonly count: number };

export function createRecallActivityAdapter(delayMs = 300) {
  const entries = new Map<string, { timer: ReturnType<typeof setTimeout> | null; value: RecallActivity | null }>();
  const listeners = new Set<() => void>();
  const key = (threadId: string, runId: string) => JSON.stringify([threadId, runId]);
  const notify = () => { for (const listener of listeners) listener(); };
  return {
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    getSnapshot(threadId: string, runId: string): RecallActivity | null { return entries.get(key(threadId, runId))?.value ?? null; },
    recallStarted(threadId: string, runId: string) {
      const id = key(threadId, runId);
      const previous = entries.get(id);
      if (previous?.timer) clearTimeout(previous.timer);
      const entry: { timer: ReturnType<typeof setTimeout> | null; value: RecallActivity | null } = { timer: null, value: null };
      entries.set(id, entry);
      if (previous?.value) notify();
      entry.timer = setTimeout(() => {
        if (entries.get(id) !== entry) return;
        entry.timer = null;
        entry.value = { status: "running" };
        notify();
      }, delayMs);
    },
    recallFinished(threadId: string, runId: string, count: number) {
      const id = key(threadId, runId);
      const entry = entries.get(id);
      if (!entry || entry.value?.status === "finished") return;
      if (entry.timer) clearTimeout(entry.timer);
      if (count > 0) {
        entry.timer = null;
        entry.value = { status: "finished", count };
        notify();
      } else {
        entries.delete(id);
        if (entry.value) notify();
      }
    },
    recallCancelled(threadId: string, runId: string) {
      const id = key(threadId, runId);
      const entry = entries.get(id);
      if (!entry) return;
      if (entry.timer) clearTimeout(entry.timer);
      entries.delete(id);
      if (entry.value) notify();
    },
  };
}

export const recallActivity = createRecallActivityAdapter();
