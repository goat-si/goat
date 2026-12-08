// Client fold of the host's subscribe_fleet_usage feed (P3-1): one fleet_usage snapshot, then
// fleet_usage_delta frames with only the machines that changed (crates/goat2-fleet/src/usage.rs
// diff). The host keeps an offline machine's last readings with its state and lastSeenAt, so the
// fold never drops a machine unless the host lists it in removed.
// Pure TypeScript: no timers, structuredClone or ES2023 array methods (Hermes).
import type { FleetMachineUsage, HostFrame } from "@goat2/contracts-rs";

export type FleetUsageFrame = Extract<HostFrame, { type: "fleet_usage" | "fleet_usage_delta" }>;

export interface FleetUsageState {
  /** seq of the last frame applied; 0 before the first snapshot. */
  readonly seq: number;
  /** Machines keyed by node id, the shape the host keeps between frames. */
  readonly byNode: ReadonlyMap<string, FleetMachineUsage>;
  /** A fleet_usage snapshot has been applied. */
  readonly hasSnapshot: boolean;
  /**
   * A delta arrived out of order (a seq gap or before any snapshot). The state stays as it was
   * until a new fleet_usage snapshot; the adapter ends the subscription and subscribes again.
   */
  readonly needsResync: boolean;
}

const EMPTY: ReadonlyMap<string, FleetMachineUsage> = new Map();

export function createFleetUsageState(): FleetUsageState {
  return { seq: 0, byNode: EMPTY, hasSnapshot: false, needsResync: false };
}

/**
 * Applies one feed frame. fleet_usage replaces everything (it also ends a resync). A delta
 * applies only when its seq is exactly one more than the state's; an older or equal seq is a
 * duplicate and returns the same state object; a gap or a delta before any snapshot sets
 * needsResync and keeps the readings. Absent updated/removed lists mean empty.
 */
export function applyFleetUsageFrame(state: FleetUsageState, frame: FleetUsageFrame): FleetUsageState {
  if (frame.type === "fleet_usage") {
    const byNode = new Map<string, FleetMachineUsage>();
    for (const machine of frame.machines) byNode.set(machine.machine.nodeId, machine);
    return { seq: frame.seq, byNode, hasSnapshot: true, needsResync: false };
  }
  if (state.needsResync) return state;
  if (!state.hasSnapshot) return { ...state, needsResync: true };
  if (frame.seq <= state.seq) return state;
  if (frame.seq !== state.seq + 1) return { ...state, needsResync: true };
  const byNode = new Map(state.byNode);
  for (const machine of frame.updated ?? []) byNode.set(machine.machine.nodeId, machine);
  for (const nodeId of frame.removed ?? []) byNode.delete(nodeId);
  return { seq: frame.seq, byNode, hasSnapshot: true, needsResync: false };
}

/** The machines sorted by node id, the order the host lists them in fleet_usage. */
export function fleetUsageMachines(state: FleetUsageState): FleetMachineUsage[] {
  const machines: FleetMachineUsage[] = [];
  state.byNode.forEach((machine) => machines.push(machine));
  machines.sort((a, b) => compareNodeIds(a.machine.nodeId, b.machine.nodeId));
  return machines;
}

function compareNodeIds(a: string, b: string): number {
  if (a < b) return -1;
  if (a > b) return 1;
  return 0;
}
