import type { MobileFleetSnapshot } from "@goat2/client/fleet-interest";
import type { Goat2FleetUsageUpdate } from "@goat2/client-runtime/goat2/usage-ledger";
import type { EnvironmentId } from "@goat2/contracts";
import type { MachineRef } from "./ledger/scopedLedgerView";

export interface UsagePeer {
  readonly via: EnvironmentId;
  readonly machine: MachineRef;
  readonly online: boolean;
  readonly reading?: Goat2FleetUsageUpdate["machines"][number];
}

// Membership comes from the phone's live fleet, never inferred from quota rows. A peer
// can have a token ledger even when it has never reported subscription limits.
export function usagePeers(
  hosts: readonly EnvironmentId[],
  snapshots: readonly MobileFleetSnapshot[],
  feeds: ReadonlyMap<string, Goat2FleetUsageUpdate["machines"]>,
): UsagePeer[] {
  const selected = new Map(hosts.map((id) => [String(id), id]));
  const routes = snapshots.filter((snapshot) => selected.has(snapshot.environmentId));
  const direct = new Set(routes.map((snapshot) => snapshot.localNodeId));
  const peers = new Map<string, UsagePeer>();
  for (const route of routes) {
    const via = selected.get(route.environmentId);
    if (!via) continue;
    const readings = new Map(feeds.get(via)?.map((row) => [row.machine.nodeId, row]));
    for (const { status } of route.machines) {
      const { machine } = status;
      if (status.hidden || status.enabled === false || direct.has(machine.nodeId)) continue;
      const online = status.state === "online";
      const previous = peers.get(machine.nodeId);
      if (previous && (previous.online || !online)) continue;
      const reading = readings.get(machine.nodeId);
      peers.set(machine.nodeId, { machine, via, online, ...(reading ? { reading } : {}) });
    }
  }
  return [...peers.values()];
}
