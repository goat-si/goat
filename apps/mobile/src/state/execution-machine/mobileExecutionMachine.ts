import { resolveDefaultExecutionMachine, type ExecutionMachineCandidate } from "@goat2/client";
import type { MobileFleetSnapshot } from "@goat2/client/fleet-interest";
import type { EnvironmentId } from "@goat2/contracts";
import { parseRemoteMachineKey } from "../../lib/fleetMachineKey";
import {
  listNewTaskFleetMachines,
  newTaskFleetMachineSelectable,
} from "../../lib/fleetLaunchMachines";
export interface MobileExecutionMachine extends ExecutionMachineCandidate {
  readonly environmentId: EnvironmentId;
}

export function mobileExecutionMachines(
  primary: EnvironmentId | null,
  environments: readonly {
    environmentId: EnvironmentId;
    label: string;
    connection: { phase: string };
  }[],
  snapshots: readonly MobileFleetSnapshot[],
) {
  const local = snapshots.find((s) => s.environmentId === primary);
  const paired = environments.map((e) => ({
    environmentId: e.environmentId,
    nodeId:
      snapshots.find((s) => s.environmentId === e.environmentId)?.localNodeId ?? e.environmentId,
    name: e.label,
    available: e.connection.phase === "connected",
  }));
  const fleet = listNewTaskFleetMachines({
    snapshots,
    preferredTransportId: primary,
    pairedEnvironmentIds: new Set(paired.map((p) => p.nodeId)),
    connectedTransportIds: new Set(paired.filter((p) => p.available).map((p) => p.environmentId)),
  });
  const machines: MobileExecutionMachine[] = [
    ...paired,
    ...fleet.map((m) => ({
      environmentId: m.environmentId,
      nodeId: m.machine.nodeId,
      name: m.label,
      available: newTaskFleetMachineSelectable(m.status),
    })),
  ];
  return {
    primary,
    machines,
    localNodeId: local?.localNodeId ?? primary,
    localName: paired.find((p) => p.environmentId === primary)?.name ?? primary ?? "",
    hubNodeId: local?.homeNodeId ?? null,
    fleetKnown: local !== undefined,
  };
}

export function resolveMobileMachine(
  catalog: ReturnType<typeof mobileExecutionMachines>,
  setting: string | undefined,
  settingsKnown: boolean,
  lastUsedNodeId: string | null,
) {
  const resolution = resolveDefaultExecutionMachine({
    ...catalog,
    setting,
    settingsKnown,
    lastUsedNodeId,
  });
  const environmentId =
    resolution.kind === "local"
      ? catalog.primary
      : resolution.kind === "remote"
        ? (catalog.machines.find((m) => m.nodeId === resolution.nodeId)?.environmentId ?? null)
        : null;
  return { resolution, environmentId };
}

export function botCreationTarget(target: ReturnType<typeof resolveMobileMachine>) {
  return target.environmentId && !parseRemoteMachineKey(target.environmentId)
    ? target.environmentId
    : null;
}
