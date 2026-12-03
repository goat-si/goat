import type { TurnMemoryReceipt } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import { memoryTurnReceipt } from "../../../../host/memoryReview.ts";
import { isTurnMemorySendPending } from "./turnMemoryReceiptScheduler.ts";

export type TurnMemoryKey = { readonly threadId: string; readonly turnId: string };
export const turnMemoryKey = ({ threadId, turnId }: TurnMemoryKey) => JSON.stringify([threadId, turnId]);
type Result = Awaited<ReturnType<typeof memoryTurnReceipt>>;
type Reader = (client: HostClient, key: TurnMemoryKey) => Promise<Result>;

/** One instance belongs to one timeline. Visible keys are ordered viewport first, newest first. */
export function createTurnMemoryViewScheduler(client: HostClient, read: Reader = memoryTurnReceipt) {
  let view = 0;
  let open = false;
  let visible: TurnMemoryKey[] = [];
  let results: ReadonlyMap<string, TurnMemoryReceipt | null> = new Map();
  let attempted = new Set<string>();
  const refreshes = new Map<string, TurnMemoryKey>();
  let timelineThreadId = "";
  let cursor: number | null = null;
  let resetCount = 0;
  const active = new Set<string>();
  const listeners = new Set<() => void>();
  const busy = new Map<string, boolean>();
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  let unsubscribe: (() => void) | undefined;

  function notify() { for (const listener of listeners) listener(); }
  function updateBusy(threadId: string, pending: boolean) {
    const wasBusy = busy.get(threadId) ?? false;
    busy.set(threadId, pending);
    if (pending && !wasBusy) {
      const timer = timers.get(threadId);
      if (timer) clearTimeout(timer);
      timers.set(threadId, setTimeout(() => { timers.delete(threadId); pump(); }, 500));
    }
  }
  function observe() {
    if (!open) return;
    const snapshot = client.getSnapshot();
    const thread = snapshot.state.threads?.[timelineThreadId];
    if (thread) {
      const newest = thread.lines.reduce((seq, line) => Math.max(seq, line.seq), 0);
      if (thread.resetCount !== resetCount || !thread.caughtUp || cursor === null) {
        cursor = thread.caughtUp ? newest : null;
        resetCount = thread.resetCount;
      } else {
        for (const line of thread.lines) {
          if (line.seq > cursor && line.type === "run.finished") {
            const key = { threadId: timelineThreadId, turnId: line.runId };
            refreshes.set(turnMemoryKey(key), key);
          }
        }
        cursor = Math.max(cursor, newest);
      }
    }
    for (const threadId of new Set([...visible, ...refreshes.values()].map((key) => key.threadId))) {
      updateBusy(threadId, isTurnMemorySendPending(snapshot, threadId));
    }
    pump();
  }
  function pump() {
    if (!open) return;
    const snapshot = client.getSnapshot();
    if (snapshot.connection !== "open") return;
    for (const key of [...refreshes.values(), ...visible]) {
      const id = turnMemoryKey(key);
      const refresh = refreshes.has(id);
      updateBusy(key.threadId, isTurnMemorySendPending(snapshot, key.threadId));
      if (active.has(key.threadId) || timers.has(key.threadId) || busy.get(key.threadId) || (!refresh && attempted.has(id))) continue;
      if (refresh) refreshes.delete(id);
      attempted.add(id);
      active.add(key.threadId);
      const generation = view;
      void Promise.resolve().then(() => {
        if (!open || view !== generation) return undefined;
        const snapshot = client.getSnapshot();
        updateBusy(key.threadId, isTurnMemorySendPending(snapshot, key.threadId));
        if ((!refresh && !visible.some((item) => turnMemoryKey(item) === id)) || snapshot.connection !== "open" ||
          busy.get(key.threadId) || timers.has(key.threadId)) {
          attempted.delete(id);
          if (refresh) refreshes.set(id, key);
          return undefined;
        }
        return read(client, key);
      }).then((outcome) => {
        if (open && view === generation && outcome?.ok) {
          results = new Map(results).set(id, outcome.value);
          notify();
        }
      }).catch(() => {
        // A failed read can be retried when the timeline is opened again.
      }).finally(() => {
        active.delete(key.threadId);
        pump();
      });
    }
  }
  function endView() {
    open = false;
    view++;
    unsubscribe?.();
    unsubscribe = undefined;
    for (const timer of timers.values()) clearTimeout(timer);
    timers.clear();
    busy.clear();
    visible = [];
    attempted.clear();
    refreshes.clear();
    cursor = null;
    results = new Map();
    notify();
  }
  return {
    beginView(threadId: string) {
      if (open) endView();
      open = true;
      view++;
      timelineThreadId = threadId;
      const thread = client.getSnapshot().state.threads?.[threadId];
      resetCount = thread?.resetCount ?? 0;
      cursor = thread?.caughtUp ? thread.lines.reduce((seq, line) => Math.max(seq, line.seq), 0) : null;
      unsubscribe = client.subscribe(observe);
    },
    endView,
    updateVisible(keys: readonly TurnMemoryKey[]) {
      if (!open) return;
      const seen = new Set<string>();
      visible = keys.filter((key) => { const id = turnMemoryKey(key); if (seen.has(id)) return false; seen.add(id); return true; });
      observe();
    },
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    getSnapshot() { return results; },
  };
}
