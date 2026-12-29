// One fleet subscription per host client for seam hooks that need the fleet (HostClient.watchFleet shares the host
// subscription; this keeps its last snapshot readable by useSyncExternalStore), and this machine's own node id from it.
import { useSyncExternalStore } from "react";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { findLocalFleetMachine } from "./localMachine.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";

export type FleetWatchable = {
  readonly watchFleetSummary?: (cb: (feed: { readonly snapshot: FleetSnapshot | null }) => void) => () => void;
  readonly watchFleet?: (cb: (feed: { readonly snapshot: FleetSnapshot | null }) => void) => () => void;
};

function fleetSummaryWatcherOf(client: FleetWatchable): ((cb: (feed: { readonly snapshot: FleetSnapshot | null }) => void) => () => void) | null {
  if (typeof client.watchFleetSummary === "function") return client.watchFleetSummary.bind(client);
  if (typeof client.watchFleet === "function") return client.watchFleet.bind(client);
  return null;
}

const NO_SUBSCRIBE = () => () => {};
const fleetSnapshots = new WeakMap<object, FleetSnapshot | null>();
const fleetSubscriptions = new WeakMap<object, (notify: () => void) => () => void>();

/** The useSyncExternalStore subscribe function for a client's fleet; the first listener starts the watch, the last stops it. */
export function watchFleetSnapshot(client: FleetWatchable): (notify: () => void) => () => void {
  let sub = fleetSubscriptions.get(client);
  if (!sub) {
    const listeners = new Set<() => void>();
    let stop: (() => void) | null = null;
    sub = (notify) => {
      listeners.add(notify);
      if (stop === null) {
        const watch = fleetSummaryWatcherOf(client);
        if (watch !== null) {
          stop = watch((feed) => {
            const next = feed.snapshot ?? null;
            if (fleetSnapshots.get(client) === next) return;
            fleetSnapshots.set(client, next);
            for (const listener of listeners) listener();
          });
        }
      }
      return () => {
        listeners.delete(notify);
        if (listeners.size === 0 && stop !== null) {
          stop();
          stop = null;
          fleetSnapshots.delete(client);
        }
      };
    };
    fleetSubscriptions.set(client, sub);
  }
  return sub;
}

/** The last fleet snapshot a watched client published, or null. */
export function readFleetSnapshot(client: FleetWatchable): FleetSnapshot | null {
  return fleetSnapshots.get(client) ?? null;
}

/** This machine's node id from a watched client's last fleet snapshot (readFleetSnapshot), for a reader outside React;
 * null while nothing watches the fleet or it is not known yet (as useLocalNodeId). */
export function readLocalNodeId(client: FleetWatchable | null | undefined): string | null {
  return client ? (findLocalFleetMachine(readFleetSnapshot(client))?.status.machine.nodeId ?? null) : null;
}

/**
 * This machine's own node id (the fleet's local machine, findLocalFleetMachine), or null while the fleet is not known
 * (no host, no fleet yet, or `enabled` false). Threads on other machines name this one by it, e.g. a launcher's
 * `launchedBy.environmentId` when this machine launched a thread on another (threadIdentity resolveLauncherOwnerNode).
 */
export function useLocalNodeId(enabled = true): string | null {
  const client = useOptionalHostClient();
  const watching = enabled && client !== null && fleetSummaryWatcherOf(client) !== null;
  return useSyncExternalStore(
    watching ? watchFleetSnapshot(client) : NO_SUBSCRIBE,
    () => (watching ? (findLocalFleetMachine(readFleetSnapshot(client))?.status.machine.nodeId ?? null) : null),
    () => null,
  );
}

export function useLocalMachineName(): string | null {
  const client = useOptionalHostClient();
  const watching = client !== null && fleetSummaryWatcherOf(client) !== null;
  return useSyncExternalStore(
    watching ? watchFleetSnapshot(client) : NO_SUBSCRIBE,
    () => (watching ? (findLocalFleetMachine(readFleetSnapshot(client))?.status.machine.name ?? null) : null),
    () => null,
  );
}
