// Parity-Pair: crates/goat2-client-core/src/fleet_projector.rs
// Platform-neutral fleet summary/delta reducer and machine-visibility selection helpers.
// Consumed by Mobile runtime (fleetFeed.ts, fleetInterest.ts) and ready for any GOAT 2 client.
import type { FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import { sameThreadCounters, threadCountersOf } from "./fleetCounters.ts";
import { fleetLiveHeadsOf } from "./fleetLiveHeads.ts";
import { fleetMachineState } from "./fleetMachineState.ts";

/** A host with the summary feed answers at once; past this a client falls back to the whole-fleet feed. */
export const FLEET_SUMMARY_FIRST_FRAME_MS = 5_000;

/** Remote machines held "visible" when none of them has work (pen_links.rs DEFAULT_MAX_ACTIVE_LINKS). */
export const VISIBLE_IDLE_MACHINES = 8;

/** Upper bound on visible holds, one ref-counted hold each; the host admits links by its own budget. */
export const VISIBLE_MACHINES_MAX = 128;

/**
 * Projects a compact `FleetMachineSummary` into the `FleetMachine` shape read by fleet consumers.
 * The host's `running`/`waiting` counts become `work` so busy machines rank first in
 * `visibleFleetMachines` and phone rows show them; with neither count nor counters on the wire `work` stays omitted,
 * never a fabricated measured 0. The host sends both counts or neither (feeds_fleet.rs `project_fleet_summary`); a lone
 * count from another producer reads its missing partner as 0. The summary carries only an agent count, so `work.agents`
 * holds no rows. The host's authoritative `ThreadCounters` (#4495, `summary.counters`) ride along as `work.counters`
 * when valid, and their running/attention are the work's counts, so the client's counter reducer orders the host's
 * updates by `(storeEpoch, counterSeq)`. The machine's live heads (#4502, `summary.liveHeads`) ride along when well
 * formed, so a client lists a busy peer's running and needs-you threads with no card link open.
 */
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
      // Switched Off here (#4778) reads as switched off from the first summary frame, before the full fleet sync.
      ...(summary.enabled !== undefined ? { enabled: summary.enabled } : {}),
      // Hidden on this hub (#4438): the phone keeps only the summary feed, so it must learn it here.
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

/**
 * Mutable backing store for the fleet summary/delta subscription reducer.
 * `byNode` holds the wire summaries; `machineByNode` and `machines` cache their projection, so a delta projects only
 * the machines it names and every other machine keeps its `FleetMachine` object. The reducer owns these fields:
 * a caller reads them and never writes them.
 */
export interface FleetSummaryState {
  homeNodeId: string | null;
  readonly byNode: Map<string, FleetMachineSummary>;
  /** The projected `FleetMachine` of each summary in `byNode`, by `machine.nodeId`. */
  readonly machineByNode: Map<string, FleetMachine>;
  /** The keys of `byNode`, sorted in code-unit order. */
  nodeIds: ReadonlyArray<string>;
  /** The projected fleet in `nodeIds` order: the list last published. */
  machines: ReadonlyArray<FleetMachine>;
}

/** Creates an empty fleet summary/delta reducer state. */
export function createFleetSummaryState(): FleetSummaryState {
  return { homeNodeId: null, byNode: new Map(), machineByNode: new Map(), nodeIds: [], machines: [] };
}

/** Frames consumed by `applyFleetSummaryFrame`. */
export type FleetSummaryFrame =
  | { readonly type: "fleet_summary"; readonly machines: ReadonlyArray<FleetMachineSummary>; readonly homeNodeId?: string }
  | {
      readonly type: "fleet_delta";
      readonly homeNodeId?: string | null;
      readonly updated?: ReadonlyArray<FleetMachineSummary> | undefined;
      readonly removed?: ReadonlyArray<string> | undefined;
    };

/** Result of applying a `fleet_summary` or `fleet_delta` frame. */
export interface FleetSummaryTransition {
  readonly homeNodeId: string | null;
  /** True only for `fleet_summary` (never for `fleet_delta`): marks the summary feed as answered. */
  readonly answered: boolean;
  /** Current fleet sorted by `machine.nodeId` in code-unit order, matching the host's list. */
  readonly machines: ReadonlyArray<FleetMachine>;
}

/** Sorts the node ids once and lists their cached machines in that order. */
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

/**
 * Lists the fleet after a delta that added no machine: the order is the one already sorted, so the prior list is
 * walked once, a removed machine is dropped and a machine not named by the delta keeps its object.
 */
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

/**
 * Applies a `fleet_summary` or `fleet_delta` frame to `state`, preserving exact wire semantics:
 * - `fleet_summary`: replaces the map, marks `answered: true`, and publishes the sorted list.
 * - `fleet_delta`: applies `updated` before `removed`, keeps `answered: false`, and always publishes
 *   (even when both arrays are empty or omitted). Only the machines in `updated` are projected again: every other
 *   machine is the same `FleetMachine` object as in the list published before, and the list is sorted again only
 *   when the delta added a machine.
 * - Any other frame returns `null`.
 */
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
    // Projected from the map, so a node id listed twice is projected once (its last summary).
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

/** A machine with running or waiting work: the host's work counts, or its sample's admission (running + waiting). */
export function fleetMachineBusy(machine: FleetMachine): boolean {
  const work = machine.work;
  if (work !== undefined && work.running + work.attention > 0) return true;
  const admission = machine.sample?.admission;
  return admission !== undefined && admission.running + admission.waiting > 0;
}

/**
 * Selects the remote machines held "visible" so the host relays their cards: machines with work come first
 * (up to `VISIBLE_MACHINES_MAX`), then idle ones in fleet order fill up to `VISIBLE_IDLE_MACHINES`.
 */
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

/**
 * Compares the visible fleet membership, online state (switched off here included, `fleetMachineState`), hidden, work/busy
 * counts, `ThreadCounters` and live heads (by their
 * `contentHash`) of two machine lists so reading-only updates (CPU, `lastSeenAt`) do not trigger unnecessary
 * republishes. A counter-order change with the same counts still compares changed: dropping it would let a later stale
 * frame look newer; a head's status flip with unchanged totals compares changed too.
 */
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
