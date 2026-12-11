// Seam (perf.md #7): replaces @goat2/client-runtime/clock (packages/client-runtime/src/clock.ts, lifted verbatim
// @916b5ccc1b2) for the lifted web files, which import this file by path. Re-exports server-clock and deadline helpers
// unchanged, and pauses periodic UI tick clocks (secondTick, minuteTick) while document.visibilityState === "hidden",
// resuming immediately on visibilitychange so hidden windows burn 0 timer CPU.
// Listed in docs/PROVENANCE.md (v1 bridge table).
import type { ClockStore } from "../../../../../packages/client-runtime/src/clock.ts";

export {
  beginServerClockSample,
  deadlineAfter,
  deadlineStore,
  endServerClockSample,
  recordServerClockSample,
  toServerClock,
  type ClockStore,
  type DeadlineStore,
} from "../../../../../packages/client-runtime/src/clock.ts";

function isDocumentHidden(): boolean {
  return typeof document !== "undefined" && document.visibilityState === "hidden";
}

export function makeVisibilityAwareTickStore<A>(read: () => A, periodMs: number): ClockStore<A> {
  let value = read();
  let timer: ReturnType<typeof setTimeout> | undefined;
  let listeningVisibility = false;
  const listeners = new Set<() => void>();

  const clearTimer = () => {
    if (timer !== undefined) {
      clearTimeout(timer);
      timer = undefined;
    }
  };

  const notifyIfChanged = () => {
    const next = read();
    if (next !== value) {
      value = next;
      for (const listener of listeners) listener();
    }
  };

  const schedule = () => {
    if (listeners.size === 0 || timer !== undefined || isDocumentHidden()) return;
    timer = setTimeout(
      () => {
        timer = undefined;
        if (isDocumentHidden()) return;
        notifyIfChanged();
        if (listeners.size > 0 && timer === undefined && !isDocumentHidden()) schedule();
      },
      periodMs - (Date.now() % periodMs),
    );
  };

  const onVisibilityChange = () => {
    if (listeners.size === 0) return;
    if (isDocumentHidden()) {
      clearTimer();
      return;
    }
    notifyIfChanged();
    schedule();
  };

  const attachVisibility = () => {
    if (listeningVisibility || typeof document === "undefined") return;
    document.addEventListener("visibilitychange", onVisibilityChange);
    listeningVisibility = true;
  };

  const detachVisibility = () => {
    if (!listeningVisibility || typeof document === "undefined") return;
    document.removeEventListener("visibilitychange", onVisibilityChange);
    listeningVisibility = false;
  };

  return {
    subscribe: (listener) => {
      const wasEmpty = listeners.size === 0;
      listeners.add(listener);
      if (wasEmpty) {
        value = read();
        attachVisibility();
        schedule();
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          clearTimer();
          detachVisibility();
        }
      };
    },
    getSnapshot: () => {
      if (listeners.size === 0) value = read();
      return value;
    },
  };
}

/** Epoch ms floored to the second, advancing on each wall-clock second while visible. */
export const secondTick: ClockStore<number> = makeVisibilityAwareTickStore(
  () => Math.floor(Date.now() / 1000) * 1000,
  1000,
);

/** ISO timestamp truncated to the minute (`YYYY-MM-DDTHH:mm`), advancing while visible. */
export const minuteTick: ClockStore<string> = makeVisibilityAwareTickStore(
  () => new Date().toISOString().slice(0, 16),
  60_000,
);
