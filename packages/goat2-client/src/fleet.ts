// Platform-neutral fleet summary/delta reducer and machine-visibility selection helpers.
// Consumed by Mobile runtime (fleetFeed.ts, fleetInterest.ts) and ready for any GOAT 2 client.
import type { FleetMachine, FleetMachineSummary } from "@goat2/contracts-rs";
import { MACHINE_COUNTER_FIELDS, machineCounterFields } from "./fleetCounters.ts";

/** A host with the summary feed answers at once; past this a client falls back to the whole-fleet feed. */
export const FLEET_SUMMARY_FIRST_FRAME_MS = 5_000;

/** Remote machines held "visible" when none of them has work (pen_links.rs DEFAULT_MAX_ACTIVE_LINKS). */
export const VISIBLE_IDLE_MACHINES = 8;

/** Upper bound on visible holds, one ref-counted hold each; the host admits links by its own budget. */
export const VISIBLE_MACHINES_MAX = 128;

/**
 * Projects a compact `FleetMachineSummary` into the `FleetMachine` shape read by fleet consumers.
 * The host's `running`/`waiting` counts become `work` so busy machines rank first in
 * `visibleFleetMachines` and phone rows show them; with neither count on the wire `work` stays omitted, never a
 * fabricated measured 0. The host sends both counts or neither (feeds_fleet.rs `project_fleet_summary`); a lone count
 * from another producer reads its missing partner as 0. The summary carries only an agent count, so `work.agents`
 * holds no rows. The Plane ① counter fields (`machineCounterFields`: completed counts, storeEpoch, counterSeq) ride
 * along on `work` when the host sends them, so the client's counter reducer can order the host's updates.
 */
export function fleetMachineOfSummary(summary: FleetMachineSummary): FleetMachine {
  const workKnown = summary.running !== undefined || summary.waiting !== undefined;
  return {
    status: {
      machine: summary.machine,
      state: summary.state,
      ...(summary.path !== undefined ? { path: summary.path } : {}),
      ...(summary.lastSeenAt !== undefined ? { lastSeenAt: summary.lastSeenAt } : {}),
      ...(summary.version !== undefined ? { version: summary.version } : {}),
    },
    ...(summary.cached === true ? { cached: true } : {}),
    ...(workKnown
      ? {
          work: {
            running: summary.running ?? 0,
            attention: summary.waiting ?? 0,
            agents: [],
            ...machineCounterFields(summary),
          },
        }
      : {}),
  };
}

/** Mutable backing store for the fleet summary/delta subscription reducer. */
export interface FleetSummaryState {
  readonly byNode: Map<string, FleetMachineSummary>;
}

/** Creates an empty fleet summary/delta reducer state. */
export function createFleetSummaryState(): FleetSummaryState {
  return { byNode: new Map() };
}

/** Frames consumed by `applyFleetSummaryFrame`. */
export type FleetSummaryFrame =
  | { readonly type: "fleet_summary"; readonly machines: ReadonlyArray<FleetMachineSummary> }
  | {
      readonly type: "fleet_delta";
      readonly updated?: ReadonlyArray<FleetMachineSummary> | undefined;
      readonly removed?: ReadonlyArray<string> | undefined;
    };

/** Result of applying a `fleet_summary` or `fleet_delta` frame. */
export interface FleetSummaryTransition {
  /** True only for `fleet_summary` (never for `fleet_delta`): marks the summary feed as answered. */
  readonly answered: boolean;
  /** Current fleet sorted by `machine.nodeId` in code-unit order, matching the host's list. */
  readonly machines: ReadonlyArray<FleetMachine>;
}

function projectSortedFleet(byNode: ReadonlyMap<string, FleetMachineSummary>): ReadonlyArray<FleetMachine> {
  return [...byNode.values()]
    .sort((a, b) => (a.machine.nodeId < b.machine.nodeId ? -1 : a.machine.nodeId > b.machine.nodeId ? 1 : 0))
    .map(fleetMachineOfSummary);
}

/**
 * Applies a `fleet_summary` or `fleet_delta` frame to `state`, preserving exact wire semantics:
 * - `fleet_summary`: replaces the map, marks `answered: true`, and publishes the sorted list.
 * - `fleet_delta`: applies `updated` before `removed`, keeps `answered: false`, and always publishes
 *   (even when both arrays are empty or omitted).
 * - Any other frame returns `null`.
 */
export function applyFleetSummaryFrame(
  state: FleetSummaryState,
  frame: FleetSummaryFrame | { readonly type: string },
): FleetSummaryTransition | null {
  if (frame.type === "fleet_summary") {
    const summaryFrame = frame as Extract<FleetSummaryFrame, { readonly type: "fleet_summary" }>;
    state.byNode.clear();
    for (const machine of summaryFrame.machines) {
      state.byNode.set(machine.machine.nodeId, machine);
    }
    return { answered: true, machines: projectSortedFleet(state.byNode) };
  }
  if (frame.type === "fleet_delta") {
    const deltaFrame = frame as Extract<FleetSummaryFrame, { readonly type: "fleet_delta" }>;
    for (const machine of deltaFrame.updated ?? []) {
      state.byNode.set(machine.machine.nodeId, machine);
    }
    for (const nodeId of deltaFrame.removed ?? []) {
      state.byNode.delete(nodeId);
    }
    return { answered: false, machines: projectSortedFleet(state.byNode) };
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
 * Compares the visible fleet membership, online state, work/busy counts and Plane ① counter fields of two machine
 * lists so reading-only updates (CPU, `lastSeenAt`) do not trigger unnecessary republishes. A counter-order change
 * with the same counts still compares changed: dropping it would let a later stale frame look newer.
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
      left?.state !== right?.state ||
      leftMachine?.work?.running !== rightMachine?.work?.running ||
      leftMachine?.work?.attention !== rightMachine?.work?.attention ||
      !sameCounterFields(leftMachine?.work, rightMachine?.work) ||
      (leftMachine !== undefined && rightMachine !== undefined && fleetMachineBusy(leftMachine) !== fleetMachineBusy(rightMachine))
    ) {
      return false;
    }
  }
  return true;
}

function sameCounterFields(left: object | undefined, right: object | undefined): boolean {
  const a = left as Readonly<Record<string, unknown>> | undefined;
  const b = right as Readonly<Record<string, unknown>> | undefined;
  return MACHINE_COUNTER_FIELDS.every((field) => a?.[field] === b?.[field]);
}
