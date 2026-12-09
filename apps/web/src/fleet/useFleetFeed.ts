// The host's fleet feed (lane R-E): one subscription for every view that shows it (HostClient.watchFleet), the last
// snapshot kept while the connection is down, renewed only on reconnect; never on focus or visibility (PRD perf.md #14).
import { useSyncExternalStore } from "react";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { FleetFeed } from "../host/client.ts";

const EMPTY: FleetFeed = { snapshot: null, unavailable: null };

interface FleetClient {
  watchFleet(cb: (feed: FleetFeed) => void): () => void;
}

interface FleetStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => FleetFeed;
}

const stores = new WeakMap<FleetClient, FleetStore>();

/** One store per host client. The client's own replay keeps the last snapshot across a disconnect. */
function fleetStore(client: FleetClient): FleetStore {
  const existing = stores.get(client);
  if (existing) return existing;
  let snapshot = EMPTY;
  const listeners = new Set<() => void>();
  let stop: (() => void) | null = null;
  const store: FleetStore = {
    subscribe(notify) {
      listeners.add(notify);
      if (stop === null) {
        stop = client.watchFleet((feed) => {
          snapshot = feed;
          for (const listener of [...listeners]) listener();
        });
      }
      return () => {
        listeners.delete(notify);
        if (listeners.size > 0 || stop === null) return;
        stop();
        stop = null;
        snapshot = EMPTY;
      };
    },
    getSnapshot() {
      return snapshot;
    },
  };
  stores.set(client, store);
  return store;
}

export function useFleetFeed(): FleetFeed & { readonly live: boolean } {
  const client = useClient();
  const store = fleetStore(client);
  const feed = useSyncExternalStore(store.subscribe, store.getSnapshot, () => EMPTY);
  const live = useHostSelector((s) => s.connection === "open", Object.is);
  return { ...feed, live };
}
