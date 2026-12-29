// Shared per-client fleet feed external store (zero useEffects).
// Split from useFleetFeed.ts so tests mocking useFleetFeed.ts remain 100% compatible.
import { useSyncExternalStore } from "react";
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { FleetFeed } from "@goat2/client";

export const EMPTY_FLEET_FEED: FleetFeed = { snapshot: null, unavailable: null };
const NO_SUBSCRIBE = () => () => {};
const READ_FALSE = () => false;

export interface FleetClient {
  watchFleet(cb: (feed: FleetFeed) => void): () => void;
  subscribe?(cb: () => void): () => void;
  subscribeConnection?(cb: () => void): () => void;
  getSnapshot?(): { readonly connection: string };
}

export interface FleetStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => FleetFeed;
}

const EMPTY_STORE: FleetStore = { subscribe: NO_SUBSCRIBE, getSnapshot: () => EMPTY_FLEET_FEED };
const stores = new WeakMap<FleetClient, FleetStore>();
let latestSnapshot: FleetSnapshot | null = null;
let latestClient: FleetClient | null = null;

export function readLatestFleetFeed(): { readonly snapshot: FleetSnapshot | null; readonly live: boolean } {
  const live = latestClient?.getSnapshot ? latestClient.getSnapshot().connection === "open" : latestSnapshot !== null;
  return { snapshot: latestSnapshot, live };
}

/** One store per host client. The client's own replay keeps the last snapshot across a disconnect. */
export function getFleetStore(client: FleetClient): FleetStore {
  const existing = stores.get(client);
  if (existing) return existing;
  let snapshot = EMPTY_FLEET_FEED;
  const listeners = new Set<() => void>();
  let stop: (() => void) | null = null;
  const store: FleetStore = {
    subscribe(notify) {
      listeners.add(notify);
      if (stop === null) {
        stop = client.watchFleet((feed) => {
          snapshot = feed;
          latestClient = client;
          latestSnapshot = feed.snapshot;
          for (const listener of [...listeners]) listener();
        });
      }
      return () => {
        listeners.delete(notify);
        if (listeners.size > 0 || stop === null) return;
        stop();
        stop = null;
        snapshot = EMPTY_FLEET_FEED;
        if (latestClient === client) {
          latestClient = null;
          latestSnapshot = null;
        }
      };
    },
    getSnapshot() {
      return snapshot;
    },
  };
  stores.set(client, store);
  return store;
}

/** Safe outside HostProvider (e.g. isolated unit tests): returns an empty non-live feed when no client is mounted. */
export function useOptionalFleetFeed(): FleetFeed & { readonly live: boolean } {
  const client = useOptionalHostClient();
  const store = client ? getFleetStore(client) : EMPTY_STORE;
  const feed = useSyncExternalStore(store.subscribe, store.getSnapshot, () => EMPTY_FLEET_FEED);
  const live = useSyncExternalStore(
    client ? (client.subscribeConnection ?? client.subscribe) : NO_SUBSCRIBE,
    client ? () => client.getSnapshot().connection === "open" : READ_FALSE,
    READ_FALSE,
  );
  return { ...feed, live };
}
