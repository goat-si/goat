import type { HostDrainState } from "../../../../fleet/fleetControlMeta.ts";
import type { FleetMachineOf as FleetMachine } from "@goat2/client/fleet-rows";
import { fleetMachineState, type Goat2FleetView } from "./fleetAdapter";

export { formatRelayBytes } from "../../../../fleet/fleetControlMeta.ts";

export type FleetStatusFilter = "all" | "online" | "offline" | "attention";

export type FleetHostControlMode = HostDrainState;

export type FleetHostControlState = Readonly<Record<string, FleetHostControlMode>>;

export interface PendingHostControlOverride {
  readonly mode: FleetHostControlMode;
  readonly baseline: FleetHostControlMode | undefined;
  readonly snapshotRef: unknown;
}

export type PendingHostControlOverrides = Readonly<Record<string, PendingHostControlOverride>>;

/**
 * Drops optimistic overrides once a newer host snapshot confirms `override.mode` or reports any
 * state different from the pre-mutation baseline, so a later external reversion back to the
 * original baseline is never masked by a stale override.
 */
export function pruneReconciledOverrides(
  snapshotDrainStates: ReadonlyMap<string, FleetHostControlMode> | undefined,
  pendingOverrides: PendingHostControlOverrides,
  currentSnapshot: unknown,
): PendingHostControlOverrides {
  let changed = false;
  const remaining: Record<string, PendingHostControlOverride> = {};
  for (const [machineId, override] of Object.entries(pendingOverrides)) {
    if (override.snapshotRef === currentSnapshot) {
      remaining[machineId] = override;
      continue;
    }
    const effectiveBaseline: FleetHostControlMode = override.baseline ?? "active";
    const effectiveSnapshot: FleetHostControlMode = snapshotDrainStates?.get(machineId) ?? "active";
    if (effectiveSnapshot === effectiveBaseline && effectiveSnapshot !== override.mode) {
      remaining[machineId] = override;
    } else {
      changed = true;
    }
  }
  return changed ? remaining : pendingOverrides;
}

/**
 * Hydrates effective per-machine host control modes from the live host snapshot's `drainStates`,
 * overlaying optimistic pending mutations until a newer host snapshot confirms the new mode or
 * transitions away from the pre-mutation baseline (preventing flicker on stale telemetry ticks).
 */
export function reconcileHostControls(
  snapshotDrainStates: ReadonlyMap<string, FleetHostControlMode> | undefined,
  pendingOverrides: PendingHostControlOverrides,
  currentSnapshot: unknown,
): FleetHostControlState {
  const effective: Record<string, FleetHostControlMode> = {};
  if (snapshotDrainStates !== undefined) {
    for (const [machineId, mode] of snapshotDrainStates) {
      effective[machineId] = mode;
    }
  }
  const activeOverrides = pruneReconciledOverrides(snapshotDrainStates, pendingOverrides, currentSnapshot);
  for (const [machineId, override] of Object.entries(activeOverrides)) {
    effective[machineId] = override.mode;
  }
  return effective;
}

export function countHostControlModes(controls: FleetHostControlState): {
  readonly cordoned: number;
  readonly draining: number;
  readonly drained: number;
} {
  let cordoned = 0;
  let draining = 0;
  let drained = 0;
  for (const mode of Object.values(controls)) {
    if (mode === "cordoned") cordoned += 1;
    else if (mode === "draining") draining += 1;
    else if (mode === "drained") drained += 1;
  }
  return { cordoned, draining, drained };
}

export const FLEET_VIRTUALIZE_THRESHOLD = 12;

/**
 * The Machines table's order. GOAT 1 lists the machines with work first and the idle ones after them (FleetPage.tsx:87-95,
 * fleetLayout.ts:120-124 fold @ 916b5ccc1b2), each group in the order the machines were added. GOAT 2 has no added
 * order (the host sends this machine, then the remotes by node id), so inside each group this machine leads and the rest
 * go by name.
 */
export function fleetTableOrder(
  machines: ReadonlyArray<FleetMachine>,
  currentMachineId: string | null,
): ReadonlyArray<FleetMachine> {
  const busy = (machine: FleetMachine) => machine.running + machine.attention + machine.reported > 0;
  const rank = (machine: FleetMachine) => (busy(machine) ? 0 : 2) + (machine.id === currentMachineId ? 0 : 1);
  return machines
    .map((machine, index) => ({ machine, index, rank: rank(machine) }))
    .sort(
      (a, b) =>
        a.rank - b.rank ||
        a.machine.label.localeCompare(b.machine.label, undefined, { sensitivity: "base", numeric: true }) ||
        a.index - b.index,
    )
    .map((entry) => entry.machine);
}

export function machineMatchesQuery(label: string, id: string, query: string): boolean {
  const normalized = query.trim().toLowerCase();
  if (normalized === "") return true;
  return label.toLowerCase().includes(normalized) || id.toLowerCase().includes(normalized);
}

export function machineMatchesStatusFilter(
  view: Goat2FleetView,
  machineId: string,
  live: boolean,
  filter: FleetStatusFilter,
): boolean {
  if (filter === "all") return true;
  const state = fleetMachineState(view.records.get(machineId)?.status);
  const machine = view.snapshot.machines.find((item) => item.id === machineId);
  if (filter === "online") {
    return live && state === "online";
  }
  if (filter === "offline") {
    return !live || state === "offline" || state === "goat_off" || state === "switched_off";
  }
  return live && (state === "update_needed" || state === "blocked" || (machine?.attention ?? 0) > 0);
}

export interface VirtualWindow {
  readonly virtualized: boolean;
  readonly startIndex: number;
  readonly endIndex: number;
  readonly topSpacerHeight: number;
  readonly bottomSpacerHeight: number;
  readonly totalHeight: number;
}

export function computeVirtualWindow(
  totalCount: number,
  scrollTop: number,
  viewportHeight: number,
  rowHeight: number,
  overscan = 3,
): VirtualWindow {
  if (totalCount <= FLEET_VIRTUALIZE_THRESHOLD) {
    return {
      virtualized: false,
      startIndex: 0,
      endIndex: totalCount,
      topSpacerHeight: 0,
      bottomSpacerHeight: 0,
      totalHeight: totalCount * rowHeight,
    };
  }
  const safeRowHeight = Math.max(1, rowHeight);
  const totalHeight = totalCount * safeRowHeight;
  const maxScrollTop = Math.max(0, totalHeight - viewportHeight);
  const clampedScrollTop = Math.min(Math.max(0, scrollTop), maxScrollTop);
  const firstVisible = Math.floor(clampedScrollTop / safeRowHeight);
  const visibleCount = Math.max(1, Math.ceil(viewportHeight / safeRowHeight));
  const startIndex = Math.max(0, firstVisible - overscan);
  const endIndex = Math.min(totalCount, firstVisible + visibleCount + overscan);
  return {
    virtualized: true,
    startIndex,
    endIndex,
    topSpacerHeight: startIndex * safeRowHeight,
    bottomSpacerHeight: Math.max(0, (totalCount - endIndex) * safeRowHeight),
    totalHeight,
  };
}
