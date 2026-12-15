// Settings › Storage › Disk usage › Compact storage, from the host's compact_storage (served when
// host_status.storageCompact is true; crates/goat2-host-ws/src/ws/storage_compact.rs). The host seals the history and
// packs the tool output of threads idle for a week; every thread reads the same afterwards. One pass works about ten
// seconds and says how many idle threads it did not reach.
import { useRef, useState, useSyncExternalStore } from "react";
import type { StorageCompaction } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { isHostedBrowserOrigin } from "../../hosted/hostedRuntime.ts";

export type StorageCompactionState =
  | { readonly kind: "idle" }
  | { readonly kind: "compacting" }
  | { readonly kind: "compacted"; readonly compaction: StorageCompaction }
  | { readonly kind: "failed"; readonly message: string; readonly reason: string | null };

export interface StorageCompactionControl {
  /** host_status.storageCompact: null while unknown or disconnected; false on older hosts and on the hosted web, whose
   * Pen session the host refuses compact_storage on (phone_policy.rs LocalUiOnly). */
  readonly capable: boolean | null;
  readonly state: StorageCompactionState;
  /** Runs one pass; resolves true once the host answered with its totals. */
  readonly compact: () => Promise<boolean>;
}

interface CapabilityStore {
  readonly subscribe: (changed: () => void) => () => void;
  readonly read: () => boolean | null;
}

const NO_CLIENT: CapabilityStore = { subscribe: () => () => {}, read: () => null };
const HOSTED: CapabilityStore = { subscribe: () => () => {}, read: () => false };
const STORES = new WeakMap<HostClient, CapabilityStore>();

/** host_status.storageCompact of one client as an external store (null until the host says), one per client. */
function capabilityStore(client: HostClient | null, hosted: boolean): CapabilityStore {
  if (hosted) return HOSTED;
  if (!client) return NO_CLIENT;
  const known = STORES.get(client);
  if (known) return known;
  let capable: boolean | null = null;
  const made: CapabilityStore = {
    subscribe: (changed) => client.watchStorageCompactCapability((value) => {
      capable = value;
      changed();
    }),
    read: () => capable,
  };
  STORES.set(client, made);
  return made;
}

const IDLE: StorageCompactionState = { kind: "idle" };

/** The host's Compact storage capability and one pass at a time, kept per client. */
export function useStorageCompaction(client: HostClient | null, hosted: boolean = isHostedBrowserOrigin()): StorageCompactionControl {
  const capability = capabilityStore(client, hosted);
  const capable = useSyncExternalStore(capability.subscribe, capability.read, capability.read);
  // The state belongs to the client it was reached on: another client starts idle.
  const [held, setHeld] = useState<{ readonly client: HostClient | null; readonly state: StorageCompactionState }>({ client, state: IDLE });
  const state = held.client === client ? held.state : IDLE;
  // A second click before React renders the compacting state must not send a second pass.
  const inFlight = useRef<HostClient | null>(null);
  const compact = async (): Promise<boolean> => {
    if (!client || inFlight.current === client) return false;
    inFlight.current = client;
    const setState = (next: StorageCompactionState) => setHeld({ client, state: next });
    const settle = (next: StorageCompactionState) => {
      if (inFlight.current === client) inFlight.current = null;
      setState(next);
    };
    setState({ kind: "compacting" });
    try {
      const result = await client.compactStorage();
      const compaction = result.ok ? result.value?.storageCompaction : undefined;
      if (compaction) settle({ kind: "compacted", compaction });
      else settle({ kind: "failed", message: result.error?.message ?? "", reason: result.error?.reason ?? null });
      return compaction !== undefined;
    } catch (error: unknown) {
      settle({ kind: "failed", message: error instanceof Error ? error.message : "", reason: null });
      return false;
    }
  };
  return { capable: hosted ? false : capable, state, compact };
}
