import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { resolveAuthoritativeMachineCounts } from "@goat2/client";
import { isThreadWorking } from "@goat2/client-runtime/state/thread-inbox";
import { selectMobileFleetMachine } from "@goat2/client/fleet-interest";
import type { EnvironmentId } from "@goat2/contracts";
import { useSyncExternalStoreWhileVisible } from "../../lib/useSyncExternalStoreWhileVisible";
import { machineTransportId, parseRemoteMachineKey, threadMachineKey } from "./threadMachine";

import { defaultHotShellKvStore, type HotShellKvStore } from "../../persistence/hot-shell-store";
import { appAtomRegistry } from "../../state/atom-registry";
import {
  FLEET_PREFERENCES_KEY,
  focusedMachineIdAtom,
  pinnedMachineIdsAtom,
  recentMachineIdsAtom,
  setFocusedMachine,
  togglePinnedMachine,
} from "../../state/steadyShells";

export const FLEET_UI_STORAGE_KEY = "goat.fleet.ui.v1";
export const MAX_PINNED_MACHINES = 5;
export const MAX_RECENT_MACHINES = 5;

export type FleetHealthFilter = "all" | "needs_you" | "online" | "offline";

/** `switched_off`: a fleet member switched Off on the computer that reports it (#4778); that computer keeps no link
 * to it, so it is neither online nor reachable, whatever presence Pen reports. */
export type FleetMachineStatus = "online" | "connecting" | "sleeping" | "offline" | "switched_off" | "error";

export interface FleetMachineSummary {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly status: FleetMachineStatus;
  readonly waitingCount: number;
  readonly runningCount: number;
  /** The counts are the host's (Plane ① authoritative counts); cached or loaded counts must not replace them. */
  readonly hostCounted?: true;
  /** The host's whole tally behind `runningCount`/`waitingCount` (its `ThreadCounters` when it sends them), with
   * `hostCounted` only. */
  readonly hostCounts?: FleetHostCounts;
  readonly displayUrl?: string;
  readonly isEnabled?: boolean;
}

export interface FleetCounts {
  readonly total: number;
  readonly online: number;
  readonly needsYou: number;
  readonly offline: number;
}

export type FleetSwitcherSectionKind = "pinned" | "recent" | "all";

export type FleetSwitcherListItem =
  | {
      readonly kind: "section";
      readonly id: string;
      readonly section: FleetSwitcherSectionKind;
      readonly count: number;
    }
  | {
      readonly kind: "all_machines";
      readonly id: "all_machines";
      readonly total: number;
      readonly online: number;
    }
  | {
      readonly kind: "machine";
      readonly id: string;
      readonly machine: FleetMachineSummary;
      readonly pinned: boolean;
      readonly section: FleetSwitcherSectionKind;
    };

export function mapConnectionStateToFleetStatus(
  connectionState: string,
  isEnabled = true,
): FleetMachineStatus {
  if (connectionState === "switched_off") return "switched_off";
  if (!isEnabled) return "sleeping";
  switch (connectionState) {
    case "connected":
      return "online";
    case "connecting":
    case "reconnecting":
      return "connecting";
    case "error":
    case "unsupported":
      return "error";
    case "available":
      return "sleeping";
    default:
      return "offline";
  }
}

export function fleetMachineNeedsYou(machine: FleetMachineSummary): boolean {
  return machine.waitingCount > 0;
}

export function fleetMachineIsOnline(machine: FleetMachineSummary): boolean {
  return machine.status === "online" || machine.status === "connecting";
}

export function fleetMachineIsOffline(machine: FleetMachineSummary): boolean {
  return (
    machine.status === "offline" ||
    machine.status === "sleeping" ||
    machine.status === "switched_off" ||
    machine.status === "error"
  );
}

/**
 * Sort order for 30-machine fleet switching:
 * 0: Needs you -> 1: Online -> 2: Connecting / Sleeping / Offline / Switched off -> 3: Error
 */
export function fleetMachineSortRank(machine: FleetMachineSummary): number {
  if (machine.waitingCount > 0) return 0;
  if (machine.status === "online") return 1;
  if (machine.status === "error") return 3;
  return 2;
}

export function compareFleetMachines(
  left: FleetMachineSummary,
  right: FleetMachineSummary,
): number {
  const rankDiff = fleetMachineSortRank(left) - fleetMachineSortRank(right);
  if (rankDiff !== 0) return rankDiff;
  if (right.waitingCount !== left.waitingCount) return right.waitingCount - left.waitingCount;
  if (right.runningCount !== left.runningCount) return right.runningCount - left.runningCount;
  return left.label.localeCompare(right.label);
}

export function computeFleetCounts(machines: ReadonlyArray<FleetMachineSummary>): FleetCounts {
  let online = 0;
  let needsYou = 0;
  let offline = 0;
  for (const machine of machines) {
    if (machine.status === "online") online += 1;
    if (machine.waitingCount > 0) needsYou += 1;
    if (fleetMachineIsOffline(machine)) offline += 1;
  }
  return {
    total: machines.length,
    online,
    needsYou,
    offline,
  };
}

export function matchesFleetHealthFilter(
  machine: FleetMachineSummary,
  filter: FleetHealthFilter,
): boolean {
  switch (filter) {
    case "all":
      return true;
    case "needs_you":
      return machine.waitingCount > 0;
    case "online":
      return fleetMachineIsOnline(machine);
    case "offline":
      return fleetMachineIsOffline(machine);
  }
}

export function filterAndSortFleetMachines(
  machines: ReadonlyArray<FleetMachineSummary>,
  options: {
    readonly query: string;
    readonly filter: FleetHealthFilter;
    /** Keep the caller's order (Library orders by its own fallback and recent activity). */
    readonly preserveOrder?: boolean;
  },
): ReadonlyArray<FleetMachineSummary> {
  const normalized = options.query.trim().toLowerCase();
  const matching = machines.filter((machine) => {
      if (!matchesFleetHealthFilter(machine, options.filter)) return false;
      if (normalized.length === 0) return true;
      return (
        machine.label.toLowerCase().includes(normalized) ||
        String(machine.environmentId).toLowerCase().includes(normalized) ||
        (machine.displayUrl?.toLowerCase().includes(normalized) ?? false)
      );
    });
  return options.preserveOrder ? matching : matching.sort(compareFleetMachines);
}

export function buildFleetSwitcherListItems(
  machines: ReadonlyArray<FleetMachineSummary>,
  options: {
    readonly query: string;
    readonly filter: FleetHealthFilter;
    readonly pinnedIds: ReadonlyArray<EnvironmentId>;
    readonly recentIds: ReadonlyArray<EnvironmentId>;
    readonly includeAllOption?: boolean;
    readonly preserveOrder?: boolean;
  },
): ReadonlyArray<FleetSwitcherListItem> {
  const counts = computeFleetCounts(machines);
  const filtered = filterAndSortFleetMachines(machines, {
    query: options.query,
    filter: options.filter,
    preserveOrder: options.preserveOrder,
  });
  const pinnedSet = new Set<string>(options.pinnedIds.slice(0, MAX_PINNED_MACHINES).map(String));
  const items: FleetSwitcherListItem[] = [];

  const isUnfiltered = options.query.trim().length === 0 && options.filter === "all";
  if (options.includeAllOption && isUnfiltered && machines.length > 0) {
    items.push({
      kind: "all_machines",
      id: "all_machines",
      total: counts.total,
      online: counts.online,
    });
  }

  if (!isUnfiltered) {
    for (const machine of filtered) {
      const id = String(machine.environmentId);
      items.push({
        kind: "machine",
        id: `search:${id}`,
        machine,
        pinned: pinnedSet.has(id),
        section: "all",
      });
    }
    return items;
  }

  const byId = new Map<string, FleetMachineSummary>();
  for (const machine of filtered) {
    byId.set(String(machine.environmentId), machine);
  }

  const pinnedMachines: FleetMachineSummary[] = [];
  for (const rawId of options.pinnedIds) {
    if (pinnedMachines.length >= MAX_PINNED_MACHINES) break;
    const found = byId.get(String(rawId));
    if (found) pinnedMachines.push(found);
  }

  const recentMachines: FleetMachineSummary[] = [];
  for (const rawId of options.recentIds) {
    if (recentMachines.length >= MAX_RECENT_MACHINES) break;
    const key = String(rawId);
    if (pinnedSet.has(key)) continue;
    const found = byId.get(key);
    if (found) recentMachines.push(found);
  }

  if (pinnedMachines.length > 0) {
    items.push({
      kind: "section",
      id: "section:pinned",
      section: "pinned",
      count: pinnedMachines.length,
    });
    for (const machine of pinnedMachines) {
      items.push({
        kind: "machine",
        id: `pinned:${String(machine.environmentId)}`,
        machine,
        pinned: true,
        section: "pinned",
      });
    }
  }

  if (recentMachines.length > 0) {
    items.push({
      kind: "section",
      id: "section:recent",
      section: "recent",
      count: recentMachines.length,
    });
    for (const machine of recentMachines) {
      items.push({
        kind: "machine",
        id: `recent:${String(machine.environmentId)}`,
        machine,
        pinned: false,
        section: "recent",
      });
    }
  }

  if (filtered.length > 0) {
    items.push({
      kind: "section",
      id: "section:all",
      section: "all",
      count: filtered.length,
    });
    for (const machine of filtered) {
      const id = String(machine.environmentId);
      items.push({
        kind: "machine",
        id: `all:${id}`,
        machine,
        pinned: pinnedSet.has(id),
        section: "all",
      });
    }
  }

  return items;
}

export interface FleetEnvironmentInput {
  readonly environmentId: EnvironmentId;
  readonly label: string;
  readonly connectionState: string;
  readonly isEnabled?: boolean;
  readonly displayUrl?: string;
  /** The host-maintained counts for a remote fleet machine (its FleetMachineWork), known even when its threads are
   * not loaded here (docs/lanes/goat2_fleet_scale_100.md M1). When present they are the machine's counts, whatever
   * threads are loaded (FLEET-P1-CLIENT-MONOTONIC-COUNTERS); the optional Plane ① fields come along when the host
   * sends them. */
  readonly hostCounts?: FleetHostCounts;
}

export interface FleetHostCounts {
  readonly running: number;
  readonly waiting: number;
  readonly completed?: number;
  readonly completedUnread?: number;
  readonly failed?: number;
  readonly total?: number;
  readonly storeEpoch?: string;
  readonly counterSeq?: number;
}

export interface FleetThreadActivityLike {
  readonly environmentId: EnvironmentId;
  readonly id: string;
  readonly archivedAt: string | null;
  readonly deletedAt: string | null;
  readonly hasActionableProposedPlan?: boolean;
  readonly hasPendingApprovals?: boolean;
  readonly hasPendingUserInput?: boolean;
  readonly pendingSubagentRequest?: EnvironmentThreadShell["pendingSubagentRequest"];
  readonly interactionMode?: EnvironmentThreadShell["interactionMode"];
  readonly latestRun?: EnvironmentThreadShell["latestRun"];
  readonly runtime?: EnvironmentThreadShell["runtime"];
  readonly source?: Pick<
    EnvironmentThreadShell["source"],
    "status" | "pendingRuntimeRequest" | "remoteMachine"
  >;
}

export interface FleetActivityInput {
  readonly inboxRefs?: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly threadId: string;
  }>;
  readonly threads?: ReadonlyArray<FleetThreadActivityLike>;
  readonly offlineEnvironmentIds?: ReadonlySet<string>;
}

export interface FleetActivityCounts {
  readonly waitingByEnv: ReadonlyMap<string, number>;
  readonly runningByEnv: ReadonlyMap<string, number>;
}

export function isFleetThreadWaiting(thread: FleetThreadActivityLike): boolean {
  if (thread.archivedAt !== null || thread.deletedAt !== null) return false;
  return (
    Boolean(thread.hasPendingApprovals) ||
    Boolean(thread.hasPendingUserInput) ||
    thread.runtime?.status === "waiting" ||
    thread.source?.status === "waiting" ||
    (thread.source?.pendingRuntimeRequest ?? null) !== null
  );
}

function isNonWaitingThreadWorking(thread: FleetThreadActivityLike): boolean {
  return isThreadWorking({
    hasActionableProposedPlan: Boolean(thread.hasActionableProposedPlan),
    hasPendingApprovals: Boolean(thread.hasPendingApprovals),
    hasPendingUserInput: Boolean(thread.hasPendingUserInput),
    pendingSubagentRequest: thread.pendingSubagentRequest ?? null,
    interactionMode: thread.interactionMode ?? "default",
    latestRun: thread.latestRun ?? null,
    runtime: thread.runtime ?? null,
  });
}

export function isFleetThreadWorking(thread: FleetThreadActivityLike): boolean {
  if (thread.archivedAt !== null || thread.deletedAt !== null) return false;
  if (isFleetThreadWaiting(thread)) return false;
  return isNonWaitingThreadWorking(thread);
}

const EMPTY_FLEET_ACTIVITY_COUNTS: FleetActivityCounts = {
  waitingByEnv: new Map(),
  runningByEnv: new Map(),
};

export function computeFleetActivityCounts(activity: FleetActivityInput): FleetActivityCounts {
  const waitingKeys = new Set<string>();
  const runningKeys = new Set<string>();
  const waitingByEnv = new Map<string, number>();
  const runningByEnv = new Map<string, number>();

  for (const ref of activity.inboxRefs ?? []) {
    const envKey = String(threadMachineKey({ environmentId: ref.environmentId, id: ref.threadId }));
    const threadKey = `${envKey}:${String(ref.threadId)}`;
    if (waitingKeys.has(threadKey)) continue;
    waitingKeys.add(threadKey);
    waitingByEnv.set(envKey, (waitingByEnv.get(envKey) ?? 0) + 1);
  }

  for (const thread of activity.threads ?? []) {
    if (thread.archivedAt !== null || thread.deletedAt !== null) continue;
    const envKey = String(threadMachineKey(thread));
    const threadKey = `${envKey}:${String(thread.id)}`;
    if (isFleetThreadWaiting(thread)) {
      if (waitingKeys.has(threadKey)) continue;
      waitingKeys.add(threadKey);
      waitingByEnv.set(envKey, (waitingByEnv.get(envKey) ?? 0) + 1);
    } else if (
      !waitingKeys.has(threadKey) &&
      !runningKeys.has(threadKey) &&
      isNonWaitingThreadWorking(thread)
    ) {
      runningKeys.add(threadKey);
      runningByEnv.set(envKey, (runningByEnv.get(envKey) ?? 0) + 1);
    }
  }

  return { waitingByEnv, runningByEnv };
}

export function mergeFleetEnvironmentInputs(
  groups: ReadonlyArray<ReadonlyArray<FleetEnvironmentInput>>,
): ReadonlyArray<FleetEnvironmentInput> {
  const byId = new Map<string, FleetEnvironmentInput>();
  for (const group of groups) {
    for (const env of group) {
      const key = String(env.environmentId);
      if (!byId.has(key)) {
        byId.set(key, env);
      }
    }
  }
  return [...byId.values()];
}

export function buildFleetMachineSummaries(
  environments: ReadonlyArray<FleetEnvironmentInput>,
  activity: FleetActivityInput = {},
): ReadonlyArray<FleetMachineSummary> {
  const envById = new Map<EnvironmentId, FleetEnvironmentInput>();
  let needsLoadedCounts = false;
  for (const env of environments) {
    if (!envById.has(env.environmentId)) {
      envById.set(env.environmentId, env);
    }
    if (env.connectionState !== "switched_off" && !env.hostCounts) {
      needsLoadedCounts = true;
    }
  }
  const offlineSet = activity.offlineEnvironmentIds;
  const remoteEnvironments = new Map<EnvironmentId, FleetEnvironmentInput>();
  for (const thread of activity.threads ?? []) {
    const machine = thread.source?.remoteMachine;
    if (!machine) continue;
    const key = threadMachineKey(thread);
    if (envById.has(key)) continue;
    const existing = remoteEnvironments.get(key);
    if (existing !== undefined && existing.label === machine.name) continue;
    const transport = envById.get(thread.environmentId);
    if (!transport) continue;
    remoteEnvironments.set(key, {
      environmentId: key,
      label: machine.name,
      connectionState: transport.connectionState,
      isEnabled: transport.isEnabled,
    });
    needsLoadedCounts = true;
  }
  const { waitingByEnv, runningByEnv } = needsLoadedCounts
    ? computeFleetActivityCounts(activity)
    : EMPTY_FLEET_ACTIVITY_COUNTS;
  const allEnvironments =
    remoteEnvironments.size > 0
      ? [...environments, ...remoteEnvironments.values()]
      : environments;
  return allEnvironments.map((env) => {
    const id = String(env.environmentId);
    // Switched Off on its hub (#4778) wins over a transport marked offline, and nothing loaded here counts for it.
    const switchedOff = env.connectionState === "switched_off";
    const status: FleetMachineStatus = switchedOff
      ? "switched_off"
      : offlineSet?.has(id) || offlineSet?.has(machineTransportId(env.environmentId))
        ? "offline"
        : mapConnectionStateToFleetStatus(env.connectionState, env.isEnabled ?? true);
    const { counts, source } = resolveAuthoritativeMachineCounts(
      env.hostCounts ? { counts: { running: env.hostCounts.running, attention: env.hostCounts.waiting } } : undefined,
      switchedOff ? { running: 0, attention: 0 } : { running: runningByEnv.get(id) ?? 0, attention: waitingByEnv.get(id) ?? 0 },
    );
    return {
      environmentId: env.environmentId,
      label: env.label,
      status,
      waitingCount: counts.attention,
      runningCount: counts.running,
      ...(source === "host" && env.hostCounts ? { hostCounted: true as const, hostCounts: env.hostCounts } : {}),
      ...(env.displayUrl !== undefined ? { displayUrl: env.displayUrl } : {}),
      ...(env.isEnabled !== undefined ? { isEnabled: env.isEnabled } : {}),
    };
  });
}

export interface FleetUiState {
  /** Session-only. A hidden page may have missed a switch away and back. */
  readonly selectionRevision: number;
  readonly selectedEnvironmentId: EnvironmentId | null;
  readonly pinnedIds: ReadonlyArray<EnvironmentId>;
  readonly recentIds: ReadonlyArray<EnvironmentId>;
  readonly switcherOpen: boolean;
}

interface PersistedFleetUiState {
  readonly selectedEnvironmentId: EnvironmentId | null;
  readonly pinnedIds: ReadonlyArray<EnvironmentId>;
  readonly recentIds: ReadonlyArray<EnvironmentId>;
}

const INITIAL_FLEET_UI_STATE: FleetUiState = {
  selectionRevision: 0,
  selectedEnvironmentId: null,
  pinnedIds: [],
  recentIds: [],
  switcherOpen: false,
};

let currentFleetUiState: FleetUiState = INITIAL_FLEET_UI_STATE;
let syncingSteadyShells = false;
const listeners = new Set<() => void>();

function sameEnvironmentIdList(
  left: ReadonlyArray<EnvironmentId>,
  right: ReadonlyArray<EnvironmentId>,
): boolean {
  if (left.length !== right.length) return false;
  for (let index = 0; index < left.length; index += 1) {
    if (left[index] !== right[index]) return false;
  }
  return true;
}

function sanitizeEnvironmentIdList(value: unknown, max: number): ReadonlyArray<EnvironmentId> {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const result: Array<EnvironmentId> = [];
  for (const entry of value) {
    if (typeof entry !== "string" || entry.length === 0) continue;
    if (seen.has(entry)) continue;
    seen.add(entry);
    result.push(entry as EnvironmentId);
    if (result.length >= max) break;
  }
  return result;
}

function readPersistedFleetUiState(
  kv: HotShellKvStore = defaultHotShellKvStore,
): PersistedFleetUiState | null {
  try {
    const raw = kv.getStringSync(FLEET_UI_STORAGE_KEY);
    if (raw === null || raw.trim() === "") return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const record = parsed as Record<string, unknown>;
    const selectedEnvironmentId =
      typeof record.selectedEnvironmentId === "string" && record.selectedEnvironmentId.length > 0
        ? (record.selectedEnvironmentId as EnvironmentId)
        : null;
    return {
      selectedEnvironmentId,
      pinnedIds: sanitizeEnvironmentIdList(record.pinnedIds, MAX_PINNED_MACHINES),
      recentIds: sanitizeEnvironmentIdList(record.recentIds, MAX_RECENT_MACHINES),
    };
  } catch {
    return null;
  }
}

function persistFleetUiState(
  state: FleetUiState,
  kv: HotShellKvStore = defaultHotShellKvStore,
): void {
  try {
    const payload: PersistedFleetUiState = {
      selectedEnvironmentId: state.selectedEnvironmentId,
      pinnedIds: state.pinnedIds,
      recentIds: state.recentIds,
    };
    kv.setStringSync(FLEET_UI_STORAGE_KEY, JSON.stringify(payload));
  } catch {
    // Ignore persistence write errors so interactive machine switching never throws.
  }
}

function syncFleetUiToSteadyShells(state: FleetUiState): void {
  syncingSteadyShells = true;
  try {
    const focus =
      state.selectedEnvironmentId === null ? null : machineTransportId(state.selectedEnvironmentId);
    if (appAtomRegistry.get(focusedMachineIdAtom) !== focus) {
      appAtomRegistry.set(focusedMachineIdAtom, focus);
    }
    if (!sameEnvironmentIdList(appAtomRegistry.get(pinnedMachineIdsAtom), state.pinnedIds)) {
      appAtomRegistry.set(pinnedMachineIdsAtom, state.pinnedIds);
    }
    if (!sameEnvironmentIdList(appAtomRegistry.get(recentMachineIdsAtom), state.recentIds)) {
      appAtomRegistry.set(recentMachineIdsAtom, state.recentIds);
    }
  } finally {
    syncingSteadyShells = false;
  }
}

function emitFleetUiState(
  next: Omit<FleetUiState, "selectionRevision">,
  options?: {
    readonly persist?: boolean;
    readonly syncSteadyShells?: boolean;
    readonly syncMobileFocus?: boolean;
  },
) {
  const { selectedEnvironmentId, selectionRevision } = currentFleetUiState;
  const selectionChanged = selectedEnvironmentId !== next.selectedEnvironmentId;
  currentFleetUiState = {
    ...next,
    selectionRevision: selectionChanged ? selectionRevision + 1 : selectionRevision,
  };
  if (selectionChanged || options?.syncMobileFocus) {
    selectMobileFleetMachine(
      next.selectedEnvironmentId === null ? null : parseRemoteMachineKey(next.selectedEnvironmentId),
    );
  }
  if (options?.persist) {
    persistFleetUiState(currentFleetUiState);
  }
  if (options?.syncSteadyShells) {
    syncFleetUiToSteadyShells(currentFleetUiState);
  }
  for (const listener of listeners) {
    listener();
  }
}

/**
 * Hydrates pinned/recent/selected machines from the synchronous L1 KV store and
 * reconciles them with `steadyShells` focus/pin/recent atoms.
 */
export function hydrateFleetUiStateFromStore(
  kv: HotShellKvStore = defaultHotShellKvStore,
): FleetUiState {
  const persisted = readPersistedFleetUiState(kv);
  if (persisted !== null) {
    const next = {
      selectedEnvironmentId: persisted.selectedEnvironmentId,
      pinnedIds: persisted.pinnedIds,
      recentIds: persisted.recentIds,
      switcherOpen: false,
    };
    emitFleetUiState(next, { persist: false, syncSteadyShells: true, syncMobileFocus: true });
    return currentFleetUiState;
  }

  const next = {
    selectedEnvironmentId: appAtomRegistry.get(focusedMachineIdAtom),
    pinnedIds: sanitizeEnvironmentIdList(
      appAtomRegistry.get(pinnedMachineIdsAtom),
      MAX_PINNED_MACHINES,
    ),
    recentIds: sanitizeEnvironmentIdList(
      appAtomRegistry.get(recentMachineIdsAtom),
      MAX_RECENT_MACHINES,
    ),
    switcherOpen: false,
  };
  emitFleetUiState(next, { persist: false, syncSteadyShells: false, syncMobileFocus: true });
  return currentFleetUiState;
}

// Keep fleetModel synchronized when steadyShells atoms are updated externally (e.g. recordMachineFocus).
appAtomRegistry.subscribe(recentMachineIdsAtom, (nextRecentRaw) => {
  if (syncingSteadyShells) return;
  const nextRecent = sanitizeEnvironmentIdList(nextRecentRaw, MAX_RECENT_MACHINES);
  if (sameEnvironmentIdList(currentFleetUiState.recentIds, nextRecent)) return;
  emitFleetUiState(
    {
      ...currentFleetUiState,
      recentIds: nextRecent,
    },
    { persist: true, syncSteadyShells: false },
  );
});

appAtomRegistry.subscribe(pinnedMachineIdsAtom, (nextPinnedRaw) => {
  if (syncingSteadyShells) return;
  const nextPinned = sanitizeEnvironmentIdList(nextPinnedRaw, MAX_PINNED_MACHINES);
  if (sameEnvironmentIdList(currentFleetUiState.pinnedIds, nextPinned)) return;
  emitFleetUiState(
    {
      ...currentFleetUiState,
      pinnedIds: nextPinned,
    },
    { persist: true, syncSteadyShells: false },
  );
});

hydrateFleetUiStateFromStore();

export function getFleetUiState(): FleetUiState {
  return currentFleetUiState;
}

export function subscribeFleetUiState(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useFleetUiState(): FleetUiState {
  return useSyncExternalStoreWhileVisible(subscribeFleetUiState, getFleetUiState);
}

export function selectFleetMachine(environmentId: EnvironmentId | null) {
  const focus = environmentId === null ? null : machineTransportId(environmentId);
  const nextRecent =
    environmentId === null
      ? currentFleetUiState.recentIds
      : [
          environmentId,
          ...currentFleetUiState.recentIds.filter((id) => id !== environmentId),
        ].slice(0, MAX_RECENT_MACHINES);
  if (
    currentFleetUiState.selectedEnvironmentId === environmentId &&
    sameEnvironmentIdList(currentFleetUiState.recentIds, nextRecent) &&
    appAtomRegistry.get(focusedMachineIdAtom) === focus
  ) {
    return;
  }
  syncingSteadyShells = true;
  try {
    setFocusedMachine(appAtomRegistry, focus);
  } finally {
    syncingSteadyShells = false;
  }
  emitFleetUiState(
    {
      ...currentFleetUiState,
      selectedEnvironmentId: environmentId,
      recentIds: nextRecent,
    },
    { persist: true, syncSteadyShells: false },
  );
}

export function togglePinFleetMachine(environmentId: EnvironmentId) {
  let nextPinned: ReadonlyArray<EnvironmentId>;
  syncingSteadyShells = true;
  try {
    nextPinned = sanitizeEnvironmentIdList(
      togglePinnedMachine(appAtomRegistry, environmentId),
      MAX_PINNED_MACHINES,
    );
  } finally {
    syncingSteadyShells = false;
  }
  emitFleetUiState(
    {
      ...currentFleetUiState,
      pinnedIds: nextPinned,
    },
    { persist: true, syncSteadyShells: false },
  );
}

/** A machine picked for one screen only (Library): it joins Recent without changing the shared selection. */
export function recordRecentFleetMachine(environmentId: EnvironmentId) {
  const nextRecent = [
    environmentId,
    ...currentFleetUiState.recentIds.filter((id) => id !== environmentId),
  ].slice(0, MAX_RECENT_MACHINES);
  if (sameEnvironmentIdList(currentFleetUiState.recentIds, nextRecent)) return;
  emitFleetUiState(
    { ...currentFleetUiState, recentIds: nextRecent },
    { persist: true, syncSteadyShells: false },
  );
}

export function setFleetSwitcherOpen(open: boolean) {
  if (currentFleetUiState.switcherOpen === open) return;
  emitFleetUiState({
    ...currentFleetUiState,
    switcherOpen: open,
  });
}

export function resetFleetUiState(kv: HotShellKvStore = defaultHotShellKvStore) {
  try {
    kv.deleteKeySync(FLEET_UI_STORAGE_KEY);
    kv.deleteKeySync(FLEET_PREFERENCES_KEY);
  } catch {
    // Ignore storage clear errors during test resets.
  }
  emitFleetUiState(INITIAL_FLEET_UI_STATE, {
    persist: false,
    syncSteadyShells: true,
    syncMobileFocus: true,
  });
}
