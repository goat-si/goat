import type { MobileFleetSnapshot } from "@goat2/client/fleet-interest";
import { fleetMachineState } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { remoteMachineKey } from "./fleetMachineKey";

type FleetMachine = MobileFleetSnapshot["machines"][number];

/** online: picking it wakes an idle link and loads its options; connecting: its link is being dialled. */
export type NewTaskFleetMachineStatus =
  | "online"
  | "connecting"
  | "offline"
  | "switched_off"
  | "update_needed";

export interface NewTaskFleetMachine {
  /** The fleet machine's key (threadMachine.remoteMachineKey): its transport and its node. */
  readonly environmentId: EnvironmentId;
  /** The paired machine whose socket relays this one. */
  readonly transportEnvironmentId: EnvironmentId;
  readonly machine: { readonly nodeId: string; readonly name: string };
  readonly label: string;
  readonly status: NewTaskFleetMachineStatus;
}

/** Whether a new thread can be started there now (the host refuses an offline or switched-off machine). */
export function newTaskFleetMachineSelectable(status: NewTaskFleetMachineStatus): boolean {
  return status === "online" || status === "connecting";
}

export function newTaskFleetMachineStatus(machine: FleetMachine): NewTaskFleetMachineStatus {
  const state = fleetMachineState(machine.status);
  if (state === "switched_off" || state === "goat_off") return "switched_off";
  if (state === "update_needed") return "update_needed";
  if (state !== "online") return "offline";
  // A last-known record is reachable once its link is up. An idle link stays pickable: the pick wakes it (#5517
  // Bug 3, the desktop picker's rule since #5528); a link still being dialled reads as connecting.
  const phase = machine.status.link?.phase;
  if (machine.cached === true && phase !== "idle" && phase !== "connected") return "connecting";
  return "online";
}

/**
 * The fleet machines New Thread lists after the paired ones: every machine a connected paired host relays, once by
 * node id. A machine the phone is also paired with directly stays its paired row (its id is its node id: GOAT 2 hosts
 * name their environment by node id, as FleetInterestSession's localNodeId). When two paired hosts relay the same
 * machine, the preferred transport's row wins, else the first.
 */
export function listNewTaskFleetMachines(input: {
  readonly snapshots: ReadonlyArray<MobileFleetSnapshot>;
  readonly connectedTransportIds: ReadonlySet<string>;
  readonly pairedEnvironmentIds: ReadonlySet<string>;
  readonly preferredTransportId: EnvironmentId | null;
}): ReadonlyArray<NewTaskFleetMachine> {
  const ordered = [...input.snapshots].sort(
    (a, b) =>
      Number(b.environmentId === input.preferredTransportId) -
      Number(a.environmentId === input.preferredTransportId),
  );
  const byNode = new Map<string, NewTaskFleetMachine>();
  for (const snapshot of ordered) {
    if (!input.connectedTransportIds.has(snapshot.environmentId)) continue;
    const transportEnvironmentId = snapshot.environmentId as EnvironmentId;
    for (const machine of snapshot.machines) {
      const { nodeId, name } = machine.status.machine;
      if (nodeId === snapshot.localNodeId || machine.status.hidden === true) continue;
      if (input.pairedEnvironmentIds.has(nodeId) || byNode.has(nodeId)) continue;
      const label = name.trim() || nodeId;
      byNode.set(nodeId, {
        environmentId: remoteMachineKey(transportEnvironmentId, nodeId),
        transportEnvironmentId,
        machine: { nodeId, name: label },
        label,
        status: newTaskFleetMachineStatus(machine),
      });
    }
  }
  return [...byNode.values()].sort(
    (a, b) =>
      Number(newTaskFleetMachineSelectable(b.status)) -
        Number(newTaskFleetMachineSelectable(a.status)) || a.label.localeCompare(b.label),
  );
}
