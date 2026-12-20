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

export type PoolBotCreationTarget =
  | { readonly kind: "standalone" }
  | { readonly kind: "waiting" }
  | { readonly kind: "direct"; readonly environmentId: EnvironmentId }
  | { readonly kind: "offline"; readonly name: string }
  | { readonly kind: "unpaired"; readonly name: string };

/** In an Auto-Hub fleet, bot creation must target the directly paired Hub owner (#6827). */
export function resolvePoolBotCreationTarget(
  catalog: ReturnType<typeof mobileExecutionMachines>,
  poolReadings: ReadonlyMap<
    string,
    {
      readonly value:
        | { readonly owner: { readonly nodeId: string } }
        | null
        | undefined;
    }
  >,
): PoolBotCreationTarget {
  const primaryEntry =
    catalog.primary !== null ? poolReadings.get(catalog.primary) : undefined;
  const pooled =
    primaryEntry !== undefined
      ? primaryEntry.value
      : [...poolReadings.values()].find((entry) => entry.value !== undefined)?.value;
  if (pooled === undefined) return { kind: "standalone" };
  if (pooled === null) return { kind: "waiting" };
  const hubNodeId = pooled.owner.nodeId;
  const directHub = catalog.machines.find(
    (m) => m.nodeId === hubNodeId && !parseRemoteMachineKey(m.environmentId),
  );
  if (directHub) {
    if (!directHub.available) return { kind: "offline", name: directHub.name };
    const hubReading = poolReadings.get(directHub.environmentId)?.value;
    if (hubReading === null) return { kind: "waiting" };
    if (hubReading !== undefined && hubReading.owner.nodeId !== hubNodeId) {
      return { kind: "waiting" };
    }
    return { kind: "direct", environmentId: directHub.environmentId };
  }
  const listedHub = catalog.machines.find((m) => m.nodeId === hubNodeId);
  return { kind: "unpaired", name: listedHub?.name ?? hubNodeId };
}
