// Every machine's provider limits for the Usage page (HostClient.watchFleetUsage, subscribe_fleet_usage): one host
// subscription for every view, the last readings kept while the connection is down and for machines gone offline.
import { useEffect, useState } from "react";
import { useClient } from "../host/HostProvider.tsx";
import type { FleetUsageFeed } from "../host/client/fleetUsageFeed.ts";

const EMPTY: FleetUsageFeed = { supported: null, live: false, machines: [], refusal: null };

export function useFleetUsageFeed(): FleetUsageFeed {
  const client = useClient();
  const [feed, setFeed] = useState<FleetUsageFeed>(EMPTY);
  // ratchet-allow react-effect-hooks -- subscribes to the host's fleet usage feed while the Usage page is mounted
  useEffect(() => client.watchFleetUsage(setFeed), [client]);
  return feed;
}
