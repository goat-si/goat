// A host_status capability flag by name (goat2_p7_bot_screens: botWorkLedger, botStallAlerts), read without an effect:
// one shared watch per client and flag while any component reads it (the botToolsCapability.ts pattern). null before
// the host answers, so a screen that needs the flag shows nothing until then.
import { useSyncExternalStore } from "react";
import type { HostClient } from "./client.ts";
import type { HostCapabilityField } from "./computerUsePermissions.ts";

type Watchable = Pick<HostClient, "watchHostCapability">;

interface Entry {
  value: boolean | null;
  readonly listeners: Set<() => void>;
  stop: (() => void) | null;
}

const entries = new WeakMap<object, Map<HostCapabilityField, Entry>>();

function entryFor(client: object, field: HostCapabilityField): Entry {
  let byField = entries.get(client);
  if (!byField) {
    byField = new Map();
    entries.set(client, byField);
  }
  let entry = byField.get(field);
  if (!entry) {
    entry = { value: null, listeners: new Set(), stop: null };
    byField.set(field, entry);
  }
  return entry;
}

const watchable = (client: Watchable | null | undefined): client is Watchable =>
  Boolean(client) && typeof client?.watchHostCapability === "function";

function subscribe(client: Watchable | null | undefined, field: HostCapabilityField, onChange: () => void): () => void {
  if (!watchable(client)) return () => {};
  const entry = entryFor(client, field);
  entry.listeners.add(onChange);
  if (!entry.stop) {
    entry.stop = client.watchHostCapability(field, (enabled) => {
      if (entry.value === enabled) return;
      entry.value = enabled;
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

/** true: the host advertises the flag; false: it does not; null: not known yet. */
export function useHostCapability(client: Watchable | null | undefined, field: HostCapabilityField): boolean | null {
  return useSyncExternalStore(
    (onChange) => subscribe(client, field, onChange),
    () => (watchable(client) ? entries.get(client)?.get(field)?.value ?? null : null),
    () => null,
  );
}

