// This computer taking the Hub over from the one that has it now, wherever that is offered (the welcome, Settings > Account).
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { armDeviceReplacement, isReplaceRunning, type DeviceReplacementSnapshot } from "./deviceReplacementStore.ts";

/**
 * The computer whose Hub could move here; null when there is none, a move already runs or the host has no such move. Only a
 * computer already in the fleet can name the Hub it takes over, and with it the computer it replaces.
 */
export function hubToTakeOver(fleet: FleetSnapshot | null, replacement: DeviceReplacementSnapshot): FleetMachine | null {
  const localId = findLocalFleetMachine(fleet)?.status.machine.nodeId;
  const hubId = fleet?.home?.nodeId;
  if (replacement.supported !== true || isReplaceRunning(replacement.status) || localId === undefined || hubId === localId) return null;
  return fleet?.machines.find((m) => m.status.machine.nodeId === hubId) ?? null;
}

export function takeOverHub(hub: FleetMachine): Promise<boolean> {
  const nodeId = hub.status.machine.nodeId;
  return armDeviceReplacement({ preferMakeHub: true, replacingNodeId: nodeId, expectedPreviousHubNodeId: nodeId });
}
