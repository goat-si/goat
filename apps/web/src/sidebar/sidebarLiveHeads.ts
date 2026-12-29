// FLEET-WIRE-3 (#4502): the status view's live head rows: every online peer's running and needs-you threads from the
// fleet feed's live heads, so an unlinked busy machine's work shows with no card link open. A thread whose full card is
// loaded here is left out (its card row wins), and a click opens the machine-scoped key, the path a remote card's row
// takes (ThreadMode's RemoteThreadPending holds the machine open until its card arrives).
import { fleetLiveHeadRows, keepFleetLiveHeadRows, type FleetLiveHeadRow, type MachineThreadCounts, type FleetFeed } from "@goat2/client";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { threadKey } from "../host/threadIdentity.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { useHostCountedMachines } from "./sidebarStatusCounts.ts";

const NONE: ReadonlyArray<FleetLiveHeadRow> = [];

/**
 * The live head rows of a fleet snapshot, threads with a loaded card (`cards`, keyed by `threadKey`) left out. None when
 * the snapshot does not say which machine is this one: this machine's heads would list its own threads twice.
 */
export function liveHeadRowsOf(
  snapshot: FleetSnapshot | null,
  cards: Readonly<Record<string, unknown>>,
): ReadonlyArray<FleetLiveHeadRow> {
  const local = findLocalFleetMachine(snapshot);
  if (snapshot === null || local === null) return NONE;
  const rows = fleetLiveHeadRows(snapshot.machines, {
    localNodeId: local.status.machine.nodeId,
    hydrated: (nodeId, threadId) => cards[threadKey(threadId, { nodeId })] !== undefined,
  });
  return rows.length === 0 ? NONE : rows;
}

/** What of a machine the rows read: a snapshot differing in nothing else (readings, counts) keeps the held one. */
function sameLiveInputs(a: FleetSnapshot | null, b: FleetSnapshot | null): boolean {
  if (a === null || b === null) return a === b;
  if (a.machines.length !== b.machines.length) return false;
  if (findLocalFleetMachine(a)?.status.machine.nodeId !== findLocalFleetMachine(b)?.status.machine.nodeId) return false;
  return a.machines.every((left: FleetMachine, i) => {
    const right = b.machines[i];
    return (
      right !== undefined &&
      left.status.machine.nodeId === right.status.machine.nodeId &&
      left.status.machine.name === right.status.machine.name &&
      left.status.state === right.status.state &&
      left.status.enabled === right.status.enabled &&
      left.cached === right.cached &&
      left.liveHeads?.contentHash === right.liveHeads?.contentHash
    );
  });
}

type FleetWatcher = {
  readonly watchFleetSummary?: (cb: (feed: FleetFeed) => void) => () => void;
  readonly watchFleet: (cb: (feed: FleetFeed) => void) => () => void;
};

interface LiveStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly get: () => FleetSnapshot | null;
  readonly rows: (snapshot: FleetSnapshot | null, cards: Readonly<Record<string, unknown>>) => ReadonlyArray<FleetLiveHeadRow>;
}

function rowsCache(): LiveStore["rows"] {
  let last: { snapshot: FleetSnapshot | null; cards: Readonly<Record<string, unknown>>; rows: ReadonlyArray<FleetLiveHeadRow> } | null = null;
  return (snapshot, cards) => {
    if (last !== null && last.snapshot === snapshot && last.cards === cards) return last.rows;
    const rows = keepFleetLiveHeadRows(last?.rows ?? NONE, liveHeadRowsOf(snapshot, cards));
    last = { snapshot, cards, rows };
    return rows;
  };
}

const NO_STORE: LiveStore = { subscribe: () => () => {}, get: () => null, rows: () => NONE };
const stores = new WeakMap<FleetWatcher, LiveStore>();

/** One store per client: the held snapshot keeps its identity while nothing the rows read changes. */
function liveStoreOf(client: FleetWatcher): LiveStore {
  const known = stores.get(client);
  if (known !== undefined) return known;
  let held: FleetSnapshot | null = null;
  const store: LiveStore = {
    subscribe: (notify) => {
      let seen = held;
      const watch = typeof client.watchFleetSummary === "function" ? client.watchFleetSummary.bind(client) : client.watchFleet.bind(client);
      return watch((feed) => {
        if (!sameLiveInputs(held, feed.snapshot)) held = feed.snapshot;
        if (seen !== held) {
          seen = held;
          notify();
        }
      });
    },
    get: () => held,
    rows: rowsCache(),
  };
  stores.set(client, store);
  return store;
}

/**
 * The live head rows of `client`'s fleet feed while a caller passes a client (none for null), loaded `cards` left out;
 * the same list (by identity) while no row changes.
 */
export function useLiveHeadRows(
  client: FleetWatcher | null,
  cards: Readonly<Record<string, unknown>>,
): ReadonlyArray<FleetLiveHeadRow> {
  const store = client === null ? NO_STORE : liveStoreOf(client);
  const snapshot = useSyncExternalStore(store.subscribe, store.get, store.get);
  return store.rows(snapshot, cards);
}

/** The status view's fleet inputs from `client`'s feed (none for null): host counts (FLEET-WIRE-1) and live head rows. */
export function useStatusFleet(
  client: FleetWatcher | null,
  cards: Readonly<Record<string, unknown>>,
): { readonly hostCountedMachines: ReadonlyMap<string, MachineThreadCounts>; readonly liveHeadRows: ReadonlyArray<FleetLiveHeadRow> } {
  return { hostCountedMachines: useHostCountedMachines(client), liveHeadRows: useLiveHeadRows(client, cards) };
}
