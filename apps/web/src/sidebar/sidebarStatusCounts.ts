// Prefer remote host totals so opening or closing a card link cannot change
// the status counts. Count local rows and peers without counters here.
import { hostCountedRemoteMachines, type MachineThreadCounts, type FleetFeed } from "@goat2/client";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";

const NONE: ReadonlyMap<string, MachineThreadCounts> = new Map();

/** Until the local machine is known, host totals could double-count its loaded rows. */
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

type FleetWatcher = {
  readonly watchFleetSummary?: (cb: (feed: FleetFeed) => void) => () => void;
  readonly watchFleet: (cb: (feed: FleetFeed) => void) => () => void;
};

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
      const watch = typeof client.watchFleetSummary === "function" ? client.watchFleetSummary.bind(client) : client.watchFleet.bind(client);
      return watch((feed) => {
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

/** Preserve map identity across fleet readings that leave counts unchanged. */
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

/** Skip both loaded rows and live heads for peers whose totals already include them. */
export function statusSectionCounts<Row>(
  buckets: {
    readonly needsYou: ReadonlyArray<Row>;
    readonly running: ReadonlyArray<Row>;
    readonly idle: ReadonlyArray<Row>;
  },
  machineOf: (thread: Row) => string | null,
  hostCounted: ReadonlyMap<string, MachineThreadCounts>,
  liveRows: ReadonlyArray<{ readonly nodeId: string; readonly status: "needs_you" | "running" }> = [],
): StatusSectionCounts {
  const loaded = (rows: ReadonlyArray<Row>) => {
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
