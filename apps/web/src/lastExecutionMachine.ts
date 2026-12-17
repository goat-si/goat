import { useSyncExternalStore } from "react";
import { normalizeLastExecutionMachine } from "@goat2/client";

const KEY = "goat2:last-execution-machine:v1";

function readLastExecutionMachine(): string | null {
  try {
    return normalizeLastExecutionMachine(window.localStorage.getItem(KEY));
  } catch {
    return null;
  }
}

const listeners = new Set<() => void>();
function subscribe(listener: () => void) {
  listeners.add(listener);
  const onStorage = (event: StorageEvent) => {
    if (event.key === KEY || event.key === null) listener();
  };
  window.addEventListener("storage", onStorage);
  return () => {
    window.removeEventListener("storage", onStorage);
    listeners.delete(listener);
  };
}

export function useLastExecutionMachine() {
  return useSyncExternalStore(subscribe, readLastExecutionMachine, () => null);
}

/** Only after the host has accepted a new thread, bot or terminal. A missing key means this machine. */
export function recordLastExecutionMachine(nodeId: string | null): void {
  try {
    const id = normalizeLastExecutionMachine(nodeId);
    if (id === null) window.localStorage.removeItem(KEY);
    else window.localStorage.setItem(KEY, id);
  } catch {
    // Storage can be disabled. The work has still started.
    return;
  }
  for (const listener of listeners) listener();
}
