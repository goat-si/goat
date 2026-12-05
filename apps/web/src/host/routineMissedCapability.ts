// goat2_p7_host_events S1: whether the connected host keeps missed routines (host_status.routineMissed), read without an effect: a
// shared watch per client while any component reads it (the botToolsCapability.ts pattern). null before a status.
import { useSyncExternalStore } from "react";
import type { HostClient } from "./client.ts";

type Watchable = Pick<HostClient, "watchRoutineMissedCapability">;

interface Entry {
  value: boolean | null;
  readonly listeners: Set<() => void>;
  stop: (() => void) | null;
}

const entries = new WeakMap<object, Entry>();

function entryFor(client: object): Entry {
  let entry = entries.get(client);
  if (!entry) {
    entry = { value: null, listeners: new Set(), stop: null };
    entries.set(client, entry);
  }
  return entry;
}

function subscribe(client: Watchable | null | undefined, onChange: () => void): () => void {
  if (!client || typeof client.watchRoutineMissedCapability !== "function") return () => {};
  const entry = entryFor(client);
  entry.listeners.add(onChange);
  if (!entry.stop) {
    entry.stop = client.watchRoutineMissedCapability((supported) => {
      if (entry.value === supported) return;
      entry.value = supported;
      for (const listener of entry.listeners) listener();
    });
  }
  return () => {
    entry.listeners.delete(onChange);
    if (entry.listeners.size === 0 && entry.stop) {
      entry.stop();
      entry.stop = null;
      entry.value = null;
    }
  };
}

const read = (client: Watchable | null | undefined): boolean | null =>
  client && typeof client.watchRoutineMissedCapability === "function" ? entries.get(client)?.value ?? null : null;

/** Whether the connected host advertises missed firing records. */
export function useRoutineMissedSupported(client: Watchable | null | undefined): boolean | null {
  return useSyncExternalStore((onChange) => subscribe(client, onChange), () => read(client), () => null);
}

