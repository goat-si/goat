// goat2_p7_host_events S1: whether the connected host keeps bot proposals (host_status.botProposals), read without an effect: a
// shared watch per client while any component reads it (the botModelPolicyCapability.ts pattern). null before a status.
import { useSyncExternalStore } from "react";
import type { HostClient } from "./client.ts";

type Watchable = Pick<HostClient, "watchBotProposalsCapability">;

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
  if (!client || typeof client.watchBotProposalsCapability !== "function") return () => {};
  const entry = entryFor(client);
  entry.listeners.add(onChange);
  if (!entry.stop) {
    entry.stop = client.watchBotProposalsCapability((supported) => {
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
  client && typeof client.watchBotProposalsCapability === "function" ? entries.get(client)?.value ?? null : null;

/** true: the host takes bot proposals; false: it does not (it would drop them); null: not known yet. */
export function useBotProposalsSupported(client: Watchable | null | undefined): boolean | null {
  return useSyncExternalStore((onChange) => subscribe(client, onChange), () => read(client), () => null);
}

