// Parity-Pair: crates/goat2-client-core/src/fleet_projector.rs
import type { FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import { sameThreadCounters, threadCountersOf } from "./fleetCounters.ts";
import { fleetLiveHeadsOf } from "./fleetLiveHeads.ts";
import { fleetMachineState } from "./fleetMachineState.ts";

export const FLEET_SUMMARY_FIRST_FRAME_MS = 5_000;

export const VISIBLE_IDLE_MACHINES = 8;

export const VISIBLE_MACHINES_MAX = 128;

/** Omits `work` when neither counts nor counters arrive on the wire (never fabricates 0). */
export function fleetMachineOfSummary(summary: FleetMachineSummary): FleetMachine {
  const counters = threadCountersOf(summary);
  const liveHeads = fleetLiveHeadsOf(summary);
  const workKnown = counters !== undefined || summary.running !== undefined || summary.waiting !== undefined;
  return {
    status: {
      machine: summary.machine,
      state: summary.state,
      ...(summary.path !== undefined ? { path: summary.path } : {}),
      ...(summary.lastSeenAt !== undefined ? { lastSeenAt: summary.lastSeenAt } : {}),
      ...(summary.version !== undefined ? { version: summary.version } : {}),
      ...(summary.enabled !== undefined ? { enabled: summary.enabled } : {}),
      ...(summary.hidden !== undefined ? { hidden: summary.hidden } : {}),
    },
    ...(summary.cached === true ? { cached: true } : {}),
    ...(workKnown
      ? {
          work: {
            running: counters?.running ?? summary.running ?? 0,
            attention: counters?.attention ?? summary.waiting ?? 0,
            agents: [],
            ...(counters !== undefined ? { counters } : {}),
          },
        }
      : {}),
    ...(liveHeads !== undefined ? { liveHeads } : {}),
  };
}

export interface FleetSummaryState {
  homeNodeId: string | null;
  readonly byNode: Map<string, FleetMachineSummary>;
  readonly machineByNode: Map<string, FleetMachine>;
  nodeIds: ReadonlyArray<string>;
  machines: ReadonlyArray<FleetMachine>;
}

export function createFleetSummaryState(): FleetSummaryState {
  return { homeNodeId: null, byNode: new Map(), machineByNode: new Map(), nodeIds: [], machines: [] };
}

export type FleetSummaryFrame =
  | { readonly type: "fleet_summary"; readonly machines: ReadonlyArray<FleetMachineSummary>; readonly homeNodeId?: string }
  | {
      readonly type: "fleet_delta";
      readonly homeNodeId?: string | null;
      readonly updated?: ReadonlyArray<FleetMachineSummary> | undefined;
      readonly removed?: ReadonlyArray<string> | undefined;
    };

export interface FleetSummaryTransition {
  readonly homeNodeId: string | null;
  /** True only for `fleet_summary` (marks the summary feed as answered). */
  readonly answered: boolean;
  readonly machines: ReadonlyArray<FleetMachine>;
}

function publishSortedFleet(state: FleetSummaryState): ReadonlyArray<FleetMachine> {
  const nodeIds = [...state.machineByNode.keys()].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const machines: FleetMachine[] = [];
  for (const nodeId of nodeIds) {
    const machine = state.machineByNode.get(nodeId);
    if (machine !== undefined) machines.push(machine);
  }
  state.nodeIds = nodeIds;
  state.machines = machines;
  return machines;
}

function publishSameOrderFleet(state: FleetSummaryState, removedAny: boolean): ReadonlyArray<FleetMachine> {
  const nodeIds: string[] = [];
  const machines: FleetMachine[] = [];
  for (const nodeId of state.nodeIds) {
    const machine = state.machineByNode.get(nodeId);
    if (machine === undefined) continue;
    if (removedAny) nodeIds.push(nodeId);
    machines.push(machine);
  }
  if (removedAny) state.nodeIds = nodeIds;
  state.machines = machines;
  return machines;
}

/** Applies `fleet_summary` or `fleet_delta` (`updated` before `removed`), reusing unchanged machine objects. */
export function applyFleetSummaryFrame(
  state: FleetSummaryState,
  frame: FleetSummaryFrame | { readonly type: string },
): FleetSummaryTransition | null {
  if (frame.type === "fleet_summary") {
    const summaryFrame = frame as Extract<FleetSummaryFrame, { readonly type: "fleet_summary" }>;
    state.homeNodeId = summaryFrame.homeNodeId ?? null;
    state.byNode.clear();
    state.machineByNode.clear();
    for (const machine of summaryFrame.machines) {
      state.byNode.set(machine.machine.nodeId, machine);
    }
    for (const [nodeId, machine] of state.byNode) {
      state.machineByNode.set(nodeId, fleetMachineOfSummary(machine));
    }
    return { answered: true, homeNodeId: state.homeNodeId, machines: publishSortedFleet(state) };
  }
  if (frame.type === "fleet_delta") {
    const deltaFrame = frame as Extract<FleetSummaryFrame, { readonly type: "fleet_delta" }>;
    if (deltaFrame.homeNodeId !== undefined) state.homeNodeId = deltaFrame.homeNodeId;
    let added = false;
    let removedAny = false;
    for (const machine of deltaFrame.updated ?? []) {
      const nodeId = machine.machine.nodeId;
      if (!state.byNode.has(nodeId)) added = true;
      state.byNode.set(nodeId, machine);
      state.machineByNode.set(nodeId, fleetMachineOfSummary(machine));
    }
    for (const nodeId of deltaFrame.removed ?? []) {
      if (state.byNode.delete(nodeId)) removedAny = true;
      state.machineByNode.delete(nodeId);
    }
    return {
      answered: false,
      homeNodeId: state.homeNodeId,
      machines: added ? publishSortedFleet(state) : publishSameOrderFleet(state, removedAny),
    };
  }
  return null;
}

export function fleetMachineBusy(machine: FleetMachine): boolean {
  const work = machine.work;
  if (work !== undefined && work.running + work.attention > 0) return true;
  const admission = machine.sample?.admission;
  return admission !== undefined && admission.running + admission.waiting > 0;
}

export function visibleFleetMachines(
  machines: ReadonlyArray<FleetMachine>,
  localNodeId: string,
): ReadonlyArray<FleetMachine> {
  const busy: FleetMachine[] = [];
  const idle: FleetMachine[] = [];
  for (const machine of machines) {
    if (machine.status.machine.nodeId === localNodeId) continue;
    (fleetMachineBusy(machine) ? busy : idle).push(machine);
  }
  const count = Math.min(VISIBLE_MACHINES_MAX, Math.max(VISIBLE_IDLE_MACHINES, busy.length));
  return [...busy, ...idle].slice(0, count);
}

/** Ignores telemetry-only fields (CPU, lastSeenAt) while still surfacing counter-order or live-head changes. */
export function sameFleetMembers(
  a: ReadonlyArray<FleetMachine>,
  b: ReadonlyArray<FleetMachine>,
): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    const leftMachine = a[i];
    const rightMachine = b[i];
    const left = leftMachine?.status;
    const right = rightMachine?.status;
    if (
      left?.machine.nodeId !== right?.machine.nodeId ||
      left?.machine.name !== right?.machine.name ||
      fleetMachineState(left) !== fleetMachineState(right) ||
      (left?.hidden === true) !== (right?.hidden === true) ||
      leftMachine?.work?.running !== rightMachine?.work?.running ||
      leftMachine?.work?.attention !== rightMachine?.work?.attention ||
      !sameThreadCounters(leftMachine?.work?.counters, rightMachine?.work?.counters) ||
      leftMachine?.liveHeads?.contentHash !== rightMachine?.liveHeads?.contentHash ||
      (leftMachine !== undefined && rightMachine !== undefined && fleetMachineBusy(leftMachine) !== fleetMachineBusy(rightMachine))
    ) {
      return false;
    }
  }
  return true;
}
