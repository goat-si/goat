// FLEET-WIRE-1 (#4495): the status view's section header counts. A remote machine whose host sends ThreadCounters is
// counted by its host (running, attention), whatever of its cards are loaded here, so attaching or detaching its link
// never moves the headers and they match the counts Mobile shows for that machine. This machine and hosts without
// counters keep counting their loaded rows.
import { hostCountedRemoteMachines, type MachineThreadCounts } from "@goat2/client";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import type { EnvironmentThreadShell } from "@goat/client-runtime/state/models";
import { useSyncExternalStore } from "react";
import type { FleetFeed } from "../../../../host/client.ts";
import { findLocalFleetMachine } from "../../../../fleet/localMachine.ts";

const NONE: ReadonlyMap<string, MachineThreadCounts> = new Map();

/**
 * The remote machines a sidebar counts by their host (`hostCountedRemoteMachines`), by node id. None when the snapshot
 * does not say which machine is this one: counting this machine's host counts on top of its loaded rows would count
 * its threads twice.
 */
export function hostCountedMachinesOf(snapshot: FleetSnapshot | null): ReadonlyMap<string, MachineThreadCounts> {
  const local = findLocalFleetMachine(snapshot);
  if (snapshot === null || local === null) return NONE;
  const counted = hostCountedRemoteMachines(snapshot.machines, local.status.machine.nodeId);
  return counted.size === 0 ? NONE : counted;
}

function sameCounted(a: ReadonlyMap<string, MachineThreadCounts>, b: ReadonlyMap<string, MachineThreadCounts>): boolean {
  if (a.size !== b.size) return false;
  for (const [nodeId, counts] of a) {
    const other = b.get(nodeId);
    if (other === undefined || other.running !== counts.running || other.attention !== counts.attention) return false;
  }
  return true;
}

type FleetWatcher = { readonly watchFleet: (cb: (feed: FleetFeed) => void) => () => void };

interface CountedStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly get: () => ReadonlyMap<string, MachineThreadCounts>;
}

const NO_STORE: CountedStore = { subscribe: () => () => {}, get: () => NONE };
const stores = new WeakMap<FleetWatcher, CountedStore>();

/** One store per client: the map keeps its identity while its counts do not change, and every subscriber is told. */
function countedStoreOf(client: FleetWatcher): CountedStore {
  const known = stores.get(client);
  if (known !== undefined) return known;
  let counted: ReadonlyMap<string, MachineThreadCounts> = NONE;
  const store: CountedStore = {
    subscribe: (notify) => {
      let seen = counted;
      return client.watchFleet((feed) => {
        const next = hostCountedMachinesOf(feed.snapshot);
        if (!sameCounted(counted, next)) counted = next;
        if (seen !== counted) {
          seen = counted;
          notify();
        }
      });
    },
    get: () => counted,
  };
  stores.set(client, store);
  return store;
}

/**
 * The host-counted remote machines of `client`'s fleet feed while a caller passes a client (none for null); a fleet
 * snapshot of new readings only keeps the same map, so it does not re-render.
 */
export function useHostCountedMachines(client: FleetWatcher | null): ReadonlyMap<string, MachineThreadCounts> {
  const store = client === null ? NO_STORE : countedStoreOf(client);
  return useSyncExternalStore(store.subscribe, store.get, store.get);
}

export interface StatusSectionCounts {
  readonly needsYou: number;
  readonly running: number;
  /** Unknown (null) when a host-counted machine is in the count: its host keeps no idle tally. */
  readonly idle: number | null;
}

/**
 * Header counts of the status sections: loaded rows of machines that are not host-counted (`machineOf` null for this
 * machine), plus each host-counted machine's attention and running counts, plus the listed live head rows (#4502) of
 * machines that are not host-counted (a host-counted machine's counts already cover its live threads).
 */
export function statusSectionCounts(
  buckets: {
    readonly needsYou: ReadonlyArray<EnvironmentThreadShell>;
    readonly running: ReadonlyArray<EnvironmentThreadShell>;
    readonly idle: ReadonlyArray<EnvironmentThreadShell>;
  },
  machineOf: (thread: EnvironmentThreadShell) => string | null,
  hostCounted: ReadonlyMap<string, MachineThreadCounts>,
  liveRows: ReadonlyArray<{ readonly nodeId: string; readonly status: "needs_you" | "running" }> = [],
): StatusSectionCounts {
  const loaded = (rows: ReadonlyArray<EnvironmentThreadShell>) => {
    if (hostCounted.size === 0) return rows.length;
    let n = 0;
    for (const thread of rows) {
      const machine = machineOf(thread);
      if (machine === null || !hostCounted.has(machine)) n += 1;
    }
    return n;
  };
  let needsYou = loaded(buckets.needsYou);
  let running = loaded(buckets.running);
  for (const counts of hostCounted.values()) {
    needsYou += counts.attention;
    running += counts.running;
  }
  for (const row of liveRows) {
    if (hostCounted.has(row.nodeId)) continue;
    if (row.status === "needs_you") needsYou += 1;
    else running += 1;
  }
  return { needsYou, running, idle: hostCounted.size === 0 ? buckets.idle.length : null };
}
