// The host's fleet feed (lane R-E): one subscription for every view that shows it (HostClient.watchFleet), the last
// snapshot kept while the connection is down, renewed only on reconnect; never on focus or visibility (PRD perf.md #14).
import { useEffect, useState } from "react";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import type { FleetFeed } from "../host/client.ts";

const EMPTY: FleetFeed = { snapshot: null, unavailable: null };

export function useFleetFeed(): FleetFeed & { readonly live: boolean } {
  const client = useClient();
  const [feed, setFeed] = useState<FleetFeed>(EMPTY);
  useEffect(() => client.watchFleet(setFeed), [client]);
  const live = useHostSelector((s) => s.connection === "open", Object.is);
  return { ...feed, live };
}
