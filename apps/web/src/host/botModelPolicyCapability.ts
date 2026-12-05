// S5c-C2: whether the connected host runs the bot model policy (host_status.botModelPolicy, S5c-C1b), read without an
// effect: a shared watch per client while any component reads it. null before a host status arrives.
import { useSyncExternalStore } from "react";
import type { HostClient } from "./client.ts";

type Watchable = Pick<HostClient, "watchBotModelPolicyCapability">;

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
  if (!client || typeof client.watchBotModelPolicyCapability !== "function") return () => {};
  const entry = entryFor(client);
  entry.listeners.add(onChange);
  if (!entry.stop) {
    entry.stop = client.watchBotModelPolicyCapability((supported) => {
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
  client && typeof client.watchBotModelPolicyCapability === "function" ? entries.get(client)?.value ?? null : null;

/** true: send approvedFallbacks / modelOverride; false: the host does not run the policy; null: not known yet. */
export function useBotModelPolicySupported(client: Watchable | null | undefined): boolean | null {
  return useSyncExternalStore((onChange) => subscribe(client, onChange), () => read(client), () => null);
}
