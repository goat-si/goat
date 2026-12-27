import type { TurnMemoryReceipt } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { HostSnapshot } from "@goat2/client";
import { memoryTurnReceipt } from "../../host/memoryReview.ts";
import { isTurnMemorySendPending } from "./turnMemoryReceiptScheduler.ts";

export type TurnMemoryKey = { readonly threadId: string; readonly turnId: string };
export const turnMemoryKey = ({ threadId, turnId }: TurnMemoryKey) => JSON.stringify([threadId, turnId]);
type Result = Awaited<ReturnType<typeof memoryTurnReceipt>>;
type Reader = (client: HostClient, key: TurnMemoryKey) => Promise<Result>;

const RETRY_DELAYS_MS = [1_000, 3_000, 10_000] as const;

interface FailureState {
  attempts: number;
  timer: ReturnType<typeof setTimeout> | null;
  exhausted: boolean;
}

/** One instance belongs to one timeline. Visible keys are ordered viewport first, newest first. */
export function createTurnMemoryViewScheduler(client: HostClient, read: Reader = memoryTurnReceipt) {
  let view = 0;
  let open = false;
  let wasOpen = false;
  let lastDisconnectCount = 0;
  let visible: TurnMemoryKey[] = [];
  let visibleIds = new Set<string>();
  let results: ReadonlyMap<string, TurnMemoryReceipt | null> = new Map();
  const loaded = new Set<string>();
  const inFlight = new Set<string>();
  const failed = new Map<string, FailureState>();
  const refreshes = new Map<string, TurnMemoryKey>();
  let timelineThreadId = "";
  let cursor: number | null = null;
  let resetCount = 0;
  const active = new Set<string>();
  const listeners = new Set<() => void>();
  const busy = new Map<string, boolean>();
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  let unsubscribe: (() => void) | undefined;
  let unsubscribeConnection: (() => void) | undefined;
  let removeVisibilityListener: (() => void) | undefined;

  function notify() { for (const listener of listeners) listener(); }

  function clearFailure(id: string) {
    const entry = failed.get(id);
    if (!entry) return;
    if (entry.timer !== null) clearTimeout(entry.timer);
    failed.delete(id);
  }

  function clearAllFailures() {
    for (const entry of failed.values()) {
      if (entry.timer !== null) clearTimeout(entry.timer);
    }
    failed.clear();
  }

  function syncConnection(snapshot: HostSnapshot): boolean {
    const isOpen = snapshot.connection === "open";
    const disconnectCount = snapshot.disconnectCount ?? lastDisconnectCount;
    const reconnected = isOpen && (!wasOpen || disconnectCount !== lastDisconnectCount);
    wasOpen = isOpen;
    lastDisconnectCount = disconnectCount;
    if (reconnected) {
      clearAllFailures();
    }
    return isOpen;
  }

  function recordFailure(id: string, key: TurnMemoryKey, wasRefresh: boolean, generation: number) {
    if (!open || view !== generation) return;
    if (!wasRefresh && !visibleIds.has(id)) {
      clearFailure(id);
      return;
    }
    if (wasRefresh) refreshes.set(id, key);
    const prev = failed.get(id);
    if (prev && prev.timer !== null) clearTimeout(prev.timer);
    const attempts = (prev?.attempts ?? 0) + 1;
    const delay = RETRY_DELAYS_MS[attempts - 1];
    if (delay === undefined) {
      failed.set(id, { attempts, timer: null, exhausted: true });
      return;
    }
    const entry: FailureState = { attempts, timer: null, exhausted: false };
    entry.timer = setTimeout(() => {
      entry.timer = null;
      if (!open || view !== generation) return;
      pump();
    }, delay);
    failed.set(id, entry);
  }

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
    syncConnection(snapshot);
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
            const id = turnMemoryKey(key);
            clearFailure(id);
            refreshes.set(id, key);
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

  function onConnectionChange() {
    if (!open) return;
    if (syncConnection(client.getSnapshot())) {
      pump();
    }
  }

  function pump() {
    if (!open) return;
    const snapshot = client.getSnapshot();
    if (!syncConnection(snapshot)) return;
    for (const key of [...refreshes.values(), ...visible]) {
      const id = turnMemoryKey(key);
      const refresh = refreshes.has(id);
      updateBusy(key.threadId, isTurnMemorySendPending(snapshot, key.threadId));
      const failure = failed.get(id);
      const blockedByFailure = failure !== undefined && (failure.timer !== null || failure.exhausted);
      if (
        active.has(key.threadId) ||
        timers.has(key.threadId) ||
        busy.get(key.threadId) ||
        inFlight.has(id) ||
        blockedByFailure ||
        (!refresh && loaded.has(id))
      ) {
        continue;
      }
      if (refresh) refreshes.delete(id);
      inFlight.add(id);
      active.add(key.threadId);
      const generation = view;
      let cancelled = false;
      void Promise.resolve().then(() => {
        if (!open || view !== generation) {
          cancelled = true;
          return undefined;
        }
        const current = client.getSnapshot();
        updateBusy(key.threadId, isTurnMemorySendPending(current, key.threadId));
        if (
          (!refresh && !visibleIds.has(id)) ||
          current.connection !== "open" ||
          busy.get(key.threadId) ||
          timers.has(key.threadId)
        ) {
          cancelled = true;
          if (refresh) refreshes.set(id, key);
          return undefined;
        }
        return read(client, key);
      }).then((outcome) => {
        if (cancelled || !open || view !== generation) return;
        if (outcome?.ok) {
          clearFailure(id);
          loaded.add(id);
          results = new Map(results).set(id, outcome.value);
          notify();
        } else {
          recordFailure(id, key, refresh, generation);
        }
      }).catch(() => {
        if (cancelled || !open || view !== generation) return;
        recordFailure(id, key, refresh, generation);
      }).finally(() => {
        if (view !== generation) return;
        inFlight.delete(id);
        active.delete(key.threadId);
        pump();
      });
    }
  }

  function endView() {
    open = false;
    wasOpen = false;
    lastDisconnectCount = 0;
    view++;
    unsubscribe?.();
    unsubscribe = undefined;
    unsubscribeConnection?.();
    unsubscribeConnection = undefined;
    removeVisibilityListener?.();
    removeVisibilityListener = undefined;
    for (const timer of timers.values()) clearTimeout(timer);
    timers.clear();
    clearAllFailures();
    busy.clear();
    visible = [];
    visibleIds = new Set();
    loaded.clear();
    inFlight.clear();
    active.clear();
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
      const snapshot = client.getSnapshot();
      wasOpen = snapshot.connection === "open";
      lastDisconnectCount = snapshot.disconnectCount ?? 0;
      const thread = snapshot.state.threads?.[threadId];
      resetCount = thread?.resetCount ?? 0;
      cursor = thread?.caughtUp ? thread.lines.reduce((seq, line) => Math.max(seq, line.seq), 0) : null;
      unsubscribe = client.subscribe(observe);
      if (typeof client.subscribeConnection === "function") {
        unsubscribeConnection = client.subscribeConnection(onConnectionChange);
      }
      if (typeof document !== "undefined" && typeof document.addEventListener === "function") {
        const onVisibilityChange = () => {
          if (!open || document.visibilityState !== "visible" || failed.size === 0) return;
          clearAllFailures();
          pump();
        };
        document.addEventListener("visibilitychange", onVisibilityChange);
        removeVisibilityListener = () => document.removeEventListener("visibilitychange", onVisibilityChange);
      }
    },
    endView,
    updateVisible(keys: readonly TurnMemoryKey[]) {
      if (!open) return;
      const nextVisible: TurnMemoryKey[] = [];
      const nextIds = new Set<string>();
      for (const key of keys) {
        const id = turnMemoryKey(key);
        if (nextIds.has(id)) continue;
        nextIds.add(id);
        nextVisible.push(key);
        if (!visibleIds.has(id) && failed.has(id)) {
          clearFailure(id);
        }
      }
      for (const prevId of visibleIds) {
        if (!nextIds.has(prevId) && !refreshes.has(prevId)) {
          clearFailure(prevId);
        }
      }
      visible = nextVisible;
      visibleIds = nextIds;
      observe();
    },
    subscribe(listener: () => void) { listeners.add(listener); return () => { listeners.delete(listener); }; },
    getSnapshot() { return results; },
  };
}
