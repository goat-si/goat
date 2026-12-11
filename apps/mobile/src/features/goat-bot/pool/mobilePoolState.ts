import type { EnvironmentId } from "@goat2/contracts";
import { fleetMachineState } from "@goat2/client";
import { getMobileFleetSnapshots, subscribeMobileFleetSnapshots } from "@goat2/client/fleet-interest";
import { poolBrainStatus, subscribePoolBrainStatus } from "@goat2/client/pool-brain";
import { useSyncExternalStore } from "react";

export function useMobilePoolBrain(environmentId: EnvironmentId | null) {
  return useSyncExternalStore(subscribePoolBrainStatus, () => poolBrainStatus(environmentId), () => null);
}

export function useMobilePoolMachines(environmentId: EnvironmentId | null) {
  const snapshots = useSyncExternalStore(subscribeMobileFleetSnapshots, getMobileFleetSnapshots, getMobileFleetSnapshots);
  return (snapshots.find((entry) => entry.environmentId === environmentId)?.machines ?? []).map(({ status }) => ({
    nodeId: status.machine.nodeId, name: status.machine.name, online: fleetMachineState(status) === "online",
  }));
}

