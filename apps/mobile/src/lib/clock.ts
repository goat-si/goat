import { deadlineStore, minuteTick } from "@goat2/client/clock";
import { useState, useSyncExternalStore } from "react";

import { useAppActive } from "./appState";
import { usePaneGate } from "./paneVisibility";

const NOOP_SUBSCRIBE = () => () => undefined;

/** Re-renders once when `deadlineMs` (epoch ms) is reached; `null` never passes. */
export function useDeadlinePassed(deadlineMs: number | null): boolean {
  const store = deadlineStore(deadlineMs);
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}

/**
 * `Date.now()` captured at mount and re-read when `deadlineMs` changes or
 * passes, so comparisons against the deadline flip exactly once.
 */
export function useNowAfter(deadlineMs: number | null): number {
  const passed = useDeadlinePassed(deadlineMs);
  const readNow = () => ({ deadlineMs, passed, nowMs: Date.now() });
  const [snapshot, setSnapshot] = useState(readNow);
  // The compiler caches a bare render-time Date.now() per instance; read it inside
  // the updater so React's restarted render receives the current clock instead.
  if (snapshot.deadlineMs !== deadlineMs || snapshot.passed !== passed) setSnapshot(readNow);
  return snapshot.nowMs;
}

/**
 * `minuteTick`'s UTC `YYYY-MM-DDTHH:mm` as epoch ms. The snapshot carries no
 * offset, and `Date.parse` reads offset-less date-times as local time.
 */
export function minuteTickToEpochMs(minute: string): number {
  return Date.parse(`${minute}:00Z`);
}

/**
 * Epoch ms floored to the minute, advancing each wall-clock minute while `enabled`
 * and the app is active. Pauses subscribing in background, when disabled, or while its
 * pane is hidden, so the shared 60s timer does not wake idle, hidden or backgrounded screens.
 */
export function useNowMinuteMs(enabled = true): number {
  const appActive = useAppActive();
  const pane = usePaneGate();
  const subscribe = enabled && appActive ? pane.gate(minuteTick.subscribe) : NOOP_SUBSCRIBE;
  return minuteTickToEpochMs(
    useSyncExternalStore(subscribe, minuteTick.getSnapshot, minuteTick.getSnapshot),
  );
}
