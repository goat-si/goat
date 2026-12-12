// The host's fleet feed (lane R-E): one subscription for every view that shows it (HostClient.watchFleet), the last
// snapshot kept while the connection is down, renewed only on reconnect; never on focus or visibility (PRD perf.md #14).
import { useSyncExternalStore } from "react";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { FleetFeed } from "../host/client.ts";
import { EMPTY_FLEET_FEED, getFleetStore } from "./fleetFeedStore.ts";

export function useFleetFeed(): FleetFeed & { readonly live: boolean } {
  const client = useClient();
  const store = getFleetStore(client);
  const feed = useSyncExternalStore(store.subscribe, store.getSnapshot, () => EMPTY_FLEET_FEED);
  const live = useHostSelector((s) => s.connection === "open", Object.is);
  return { ...feed, live };
}
