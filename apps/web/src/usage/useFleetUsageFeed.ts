// Every machine's provider limits for the Usage page and remote thread telemetry (HostClient.watchFleetUsage,
// subscribe_fleet_usage): one host subscription for every view, the last readings kept while the connection is down
// and for machines gone offline.
import { useEffect, useState } from "react";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import type { FleetUsageFeed } from "@goat2/client";

const EMPTY: FleetUsageFeed = { supported: null, live: false, machines: [], refusal: null };

export function useFleetUsageFeed(enabled = true): FleetUsageFeed {
  const client = useOptionalHostClient();
  const [held, setHeld] = useState<{ readonly client: HostClient; readonly value: FleetUsageFeed } | null>(null);
  const canWatch = enabled && client !== null && typeof client.watchFleetUsage === "function";
  // ratchet-allow react-effect-hooks -- subscribes to the host's fleet usage feed when mounted and enabled
  useEffect(() => {
    if (!canWatch) return;
    const stop = client.watchFleetUsage((value) => setHeld({ client, value }));
    return () => {
      stop();
      setHeld(null);
    };
  }, [canWatch, client]);
  return canWatch && held !== null && held.client === client ? held.value : EMPTY;
}
