// A shared clock that ticks once a minute while anything reads it (the 10-minute idle fold), without an effect hook.
import { visibleInterval } from "../lib/visibleInterval.ts";
import { useSyncExternalStore } from "react";

let now = Date.now();
let stop: (() => void) | undefined;
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (stop === undefined) {
    now = Date.now();
    stop = visibleInterval(() => {
      now = Date.now();
      for (const l of listeners) l();
    }, 60_000);
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      stop?.();
      stop = undefined;
    }
  };
}

const read = () => now;

/** Milliseconds since the epoch, refreshed every minute. */
export function useMinuteNow(): number {
  return useSyncExternalStore(subscribe, read, read);
}
