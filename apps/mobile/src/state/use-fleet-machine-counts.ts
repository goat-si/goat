import { fleetMachineState } from "@goat2/client";
import {
  getMobileFleetSnapshots,
  subscribeMobileFleetSnapshots,
  type MobileFleetSnapshot,
} from "@goat2/client/fleet-interest";
import { useCallback, useMemo, useRef, useSyncExternalStore } from "react";

import { useWorkspaceState } from "./workspace";

export interface FleetCountEnvironmentInput {
  readonly environmentId: string;
  readonly connectionState?: string;
  readonly isEnabled?: boolean;
}

export interface FleetMachineCounts {
  readonly pairedTotal: number;
  readonly pairedOnline: number;
  readonly fleetTotal: number;
  readonly fleetOnline: number;
}

const NOOP_UNSUBSCRIBE = () => undefined;

function sameRelevantMachineCountRow(
  left: MobileFleetSnapshot["machines"][number],
  right: MobileFleetSnapshot["machines"][number],
): boolean {
  if (left === right) return true;
  const a = left.status;
  const b = right.status;
  return (
    a.machine.nodeId === b.machine.nodeId &&
    a.state === b.state &&
    (a.hidden === true) === (b.hidden === true) &&
    fleetMachineState(a) === fleetMachineState(b)
  );
}

function sameRelevantSnapshots(
  left: ReadonlyArray<MobileFleetSnapshot>,
  right: ReadonlyArray<MobileFleetSnapshot>,
): boolean {
  if (left === right) return true;
  if (left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const a = left[i];
    const b = right[i];
    if (
      !a ||
      !b ||
      a.environmentId !== b.environmentId ||
      a.localNodeId !== b.localNodeId ||
      a.machines.length !== b.machines.length
    ) {
      return false;
    }
    for (let j = 0; j < a.machines.length; j += 1) {
      const leftMachine = a.machines[j];
      const rightMachine = b.machines[j];
      if (!leftMachine || !rightMachine || !sameRelevantMachineCountRow(leftMachine, rightMachine)) {
        return false;
      }
    }
  }
  return true;
}

let lastRawSnapshots: ReadonlyArray<MobileFleetSnapshot> | null = null;
let lastRawLength = -1;
let lastProjectedSnapshots: ReadonlyArray<MobileFleetSnapshot> = [];

function getFleetCountSnapshots(): ReadonlyArray<MobileFleetSnapshot> {
  const raw = getMobileFleetSnapshots();
  if (raw === lastRawSnapshots && raw.length === lastRawLength) {
    return lastProjectedSnapshots;
  }
  lastRawSnapshots = raw;
  lastRawLength = raw.length;
  if (sameRelevantSnapshots(lastProjectedSnapshots, raw)) {
    return lastProjectedSnapshots;
  }
  lastProjectedSnapshots = raw;
  return raw;
}

function useVisibleFleetCountSnapshots(visible: boolean): ReadonlyArray<MobileFleetSnapshot> {
  const held = useRef<ReadonlyArray<MobileFleetSnapshot> | null>(null);
  const subscribe = useCallback(
    (onChange: () => void) =>
      visible ? subscribeMobileFleetSnapshots(onChange) : NOOP_UNSUBSCRIBE,
    [visible],
  );
  const getSnapshot = () => {
    if (visible || held.current === null) {
      held.current = getFleetCountSnapshots();
    }
    return held.current;
  };
  return useSyncExternalStore(subscribe, getSnapshot, getFleetCountSnapshots);
}

/**
 * Computes direct paired host counts alongside total fleet machine counts (paired hosts plus
 * non-hidden relayed peers from live fleet snapshots), matching `fleetSnapshotEnvironments` +
 * `computeFleetCounts`.
 */
export function computeFleetMachineCounts(
  environments: ReadonlyArray<FleetCountEnvironmentInput>,
  fleetSnapshots: ReadonlyArray<MobileFleetSnapshot>,
): FleetMachineCounts {
  const envById = new Map<string, FleetCountEnvironmentInput>();
  let pairedTotal = 0;
  let pairedOnline = 0;

  for (const env of environments) {
    const key = String(env.environmentId);
    if (envById.has(key)) continue;
    envById.set(key, env);
    pairedTotal += 1;
    if (env.isEnabled !== false && env.connectionState === "connected") {
      pairedOnline += 1;
    }
  }

  let fleetTotal = pairedTotal;
  let fleetOnline = pairedOnline;
  const seenPeers = new Set<string>();

  for (const snapshot of fleetSnapshots) {
    const transport = envById.get(snapshot.environmentId);
    if (!transport) continue;
    for (const { status } of snapshot.machines) {
      if (status.machine.nodeId === snapshot.localNodeId || status.hidden === true) {
        continue;
      }
      const peerKey = `${snapshot.environmentId}\0${status.machine.nodeId}`;
      if (seenPeers.has(peerKey)) continue;
      seenPeers.add(peerKey);
      fleetTotal += 1;
      const switchedOff = fleetMachineState(status) === "switched_off";
      if (!switchedOff && transport.isEnabled !== false && status.state === "online") {
        fleetOnline += 1;
      }
    }
  }

  return {
    pairedTotal,
    pairedOnline,
    fleetTotal,
    fleetOnline,
  };
}

/** Lightweight fleet machine counts for callers that already hold workspace environments. */
export function useFleetMachineCountsForEnvironments(
  environments: ReadonlyArray<FleetCountEnvironmentInput>,
  options?: { readonly visible?: boolean },
): FleetMachineCounts {
  const visible = options?.visible ?? true;
  const fleetSnapshots = useVisibleFleetCountSnapshots(visible);
  return useMemo(
    () => computeFleetMachineCounts(environments, fleetSnapshots),
    [environments, fleetSnapshots],
  );
}

/** Lightweight paired-host + relayed-fleet counts for non-fleet screens (Account menu, Settings). */
export function useFleetMachineCounts(options?: { readonly visible?: boolean }): FleetMachineCounts {
  const visible = options?.visible ?? true;
  const workspace = useWorkspaceState(visible);
  return useFleetMachineCountsForEnvironments(workspace.environments, { visible });
}
