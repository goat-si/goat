// Keep offline machines in the same order. Reordering on status changes restarts every
// machine's feed and makes the library flicker.
import { useEffect, useState } from "react";
import type { FleetSnapshot, MachineRef } from "@goat2/contracts-rs";
import { useFleetFeed } from "../fleet/useFleetFeed.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { fleetMachineOnline } from "@goat2/client";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { getHostedWorkspaceSnapshot } from "../hosted/hostedRuntime.ts";

/** The name of the machine the hosted web is connected to; "" when it does not say. */
export function connectedHostName(): string {
  const { hosts, activeNodeId } = getHostedWorkspaceSnapshot();
  return hosts.find((host) => host.nodeId === activeNodeId)?.name ?? "";
}

/** Every other machine the fleet lists, by name then node id (never by state, so answers never reorder it). */
export function artifactMachinesOf(snapshot: FleetSnapshot | null): readonly MachineRef[] {
  if (!snapshot) return [];
  const local = findLocalFleetMachine(snapshot)?.status.machine.nodeId ?? null;
  const byNode = new Map<string, MachineRef>();
  for (const m of snapshot.machines) {
    const ref = m.status.machine;
    if (ref.nodeId !== local && !byNode.has(ref.nodeId)) byNode.set(ref.nodeId, ref);
  }
  return [...byNode.values()].sort((a, b) => a.name.localeCompare(b.name) || a.nodeId.localeCompare(b.nodeId));
}

// One object per machine (node id and name), so a new fleet snapshot of the same machines hands the views the same
// MachineRef and the same list, and a memoized machine section keeps its props.
const interned = new Map<string, MachineRef>();
const lists = new Map<string, readonly (MachineRef | null)[]>();
/** Bounds for both caches: past them a cache starts again (only object identity is lost, never data). */
const MAX_INTERNED = 1024;
const MAX_LISTS = 32;

/** The same object for the same machine (node id and name) every time. */
export function internMachine(machine: MachineRef): MachineRef {
  const key = machine.nodeId + "\u0000" + machine.name;
  let hit = interned.get(key);
  if (!hit) {
    if (interned.size >= MAX_INTERNED) interned.clear();
    hit = { nodeId: machine.nodeId, name: machine.name };
    interned.set(key, hit);
  }
  return hit;
}

/** This machine (null), then every other machine the fleet lists; the same array while the set and names stay. */
export function useArtifactMachines(): readonly (MachineRef | null)[] {
  const fleet = useFleetFeed();
  const remote = artifactMachinesOf(fleet.snapshot).map(internMachine);
  const key = remote.map((m) => m.nodeId + "\u0000" + m.name).join("\u0001");
  let list = lists.get(key);
  if (!list) {
    if (lists.size >= MAX_LISTS) lists.clear();
    list = [null, ...remote];
    lists.set(key, list);
  }
  return list;
}

// Unknown and local machines count as online here. Subscribe only to changes in the offline flag.
export function useArtifactMachineOffline(machine: MachineRef | null): boolean {
  const client = useOptionalHostClient();
  const [offline, setOffline] = useState(false);
  const nodeId = machine?.nodeId ?? null;
  // oxlint-disable-next-line goat/react-effect-budget -- Follows the host's fleet feed for one machine's online state.
  useEffect(() => {
    if (!client || nodeId === null) { setOffline(false); return; }
    const watch = typeof client.watchFleetSummary === "function" ? client.watchFleetSummary.bind(client) : client.watchFleet.bind(client);
    return watch((feed) => {
      const listed = feed.snapshot?.machines.find((m) => m.status.machine.nodeId === nodeId);
      setOffline(listed !== undefined && !fleetMachineOnline(listed.status));
    });
  }, [client, nodeId]);
  return offline;
}
