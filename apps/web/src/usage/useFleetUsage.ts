// Every machine's provider limits for the Usage page and Settings > Providers (lane goat2_p6_fleet_usage): one
// subscription for every view (HostClient.watchFleetUsage), sent only where host_status says the host serves it.
import { useEffect, useState } from "react";
import { buildFleetLimits, type FleetLimitRow } from "@goat2/usage-model";
import { useClient } from "../host/HostProvider.tsx";
import type { HostClient } from "../host/client.ts";
import type { FleetUsageFeed } from "../host/fleetUsage.ts";

const INITIAL: FleetUsageFeed = { state: "unknown", machines: null, message: null };

export function useFleetUsage(): FleetUsageFeed {
  const client = useClient();
  const [feed, setFeed] = useState<FleetUsageFeed>(INITIAL);
  // ratchet-allow react-effect-hooks -- subscribe to the host's fleet usage feed for the view's lifetime
  useEffect(() => {
    // A client double without the feed (component tests) leaves the view on this machine alone.
    const watch = (client as Partial<HostClient>).watchFleetUsage;
    return typeof watch === "function" ? watch.call(client, setFeed) : undefined;
  }, [client]);
  return feed;
}

/** How often a view that shows reading ages re-renders while open (the five-minute grey must happen without a frame). */
export const READING_AGE_TICK_MS = 30_000;

/** Re-render every READING_AGE_TICK_MS so ages and the stale grey move while nothing else changes. */
export function useReadingAgeTick(): void {
  const [, setTick] = useState(0);
  // ratchet-allow react-effect-hooks -- a bounded clock so reading ages and the five-minute grey move while open
  useEffect(() => {
    const timer = window.setInterval(() => setTick((n) => n + 1), READING_AGE_TICK_MS);
    return () => window.clearInterval(timer);
  }, []);
}

/** This machine in the feed: the host sends no lastSeenAt for itself (FleetMachineUsage contract). */
export function localFleetNodeId(feed: FleetUsageFeed): string | null {
  return feed.machines?.find((m) => m.lastSeenAt === undefined)?.machine.nodeId ?? null;
}


/**
 * The fleet row of an instance's account (lane goat2_p6_fleet_usage): present when the instance's limits carry an
 * account key and another machine reports the same account, so Settings > Providers can show the freshest reading per
 * window and the machines that use it. Null otherwise (the section shows this machine's reading alone).
 */
export function fleetRowFor(
  driver: string,
  accountKey: string | undefined,
  machines: FleetUsageFeed["machines"],
  now: number,
): FleetLimitRow | null {
  if (accountKey === undefined || machines === null) return null;
  const row = buildFleetLimits(machines, now)
    .find((section) => section.driver === driver)
    ?.rows.find((candidate) => candidate.accountKey === accountKey);
  return row !== undefined && row.machines.length > 1 ? row : null;
}
