import {
  getMobileFleetSnapshots,
  subscribeMobileFleetSnapshots,
  type MobileFleetSnapshot,
} from "@goat2/client/fleet-interest";
import {
  createContext,
  startTransition,
  use,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  createMachineCounterStore,
  fleetMachineOnline,
  fleetMachineState,
  machineCountsOfWork,
  sameThreadCounters,
  type MachineCounterStore,
  type MachineThreadCounts,
} from "@goat2/client";
import { presentThreadShell } from "@goat2/client-runtime/state/models";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import type {
  EnvironmentId,
  OrchestrationV2ThreadShell,
  ScopedThreadRef,
  ThreadId,
} from "@goat2/contracts";
import { Atom } from "effect/reactivity";

import * as V5WorkspaceContext from "../../native/v5-workspace-context";
import type {
  CompactMachineSummary,
  HotShellSnapshot,
} from "../../persistence/hot-shell-store";
import { foregroundResumeCoordinator } from "../../state/foreground-resume-coordinator";
import {
  applyRustShellMachineCountsToSummaries,
  type RustShellMachineCountsSummary,
} from "../../state/rustShellQueries";
import { useRustShellMachineCounts } from "../../state/useRustShellQueries";
import { MAX_LIVE_MACHINES } from "../../state/steadyShells";
import * as ThreadsState from "../../state/threads";
import { useAtomValueWhileVisible } from "../../state/use-visible-atom-value";
import * as WorkspaceState from "../../state/workspace";
import type { WorkspaceEnvironment } from "../../state/workspaceModel";
import {
  buildFleetMachineSummaries,
  isFleetThreadWaiting,
  isFleetThreadWorking,
  mergeFleetEnvironmentInputs,
  type FleetActivityInput,
  type FleetEnvironmentInput,
  type FleetHostCounts,
  type FleetMachineSummary,
  type FleetThreadActivityLike,
} from "./fleetModel";
import { parseRemoteMachineKey, remoteMachineKey } from "./threadMachine";
import { displayStore, useDisplayGenerations } from "../../persistence/pairedDisplayCache";

interface InboxSummaryLike {
  readonly count?: number;
  readonly refs?: ReadonlyArray<ScopedThreadRef>;
}

export interface BoundedFleetLiveState {
  readonly liveMachineIds: ReadonlyArray<EnvironmentId>;
  /**
   * The live machines' threads as of their last change that matters to machine summaries (membership, machine,
   * waiting or working). A change of anything else keeps this state, so the lists reading it do not render.
   */
  readonly threads: ReadonlyArray<EnvironmentThreadShell>;
}

const EMPTY_INBOX_SUMMARY_ATOM = Atom.make<InboxSummaryLike>({ count: 0, refs: [] }).pipe(
  Atom.withLabel("mobile-fleet:empty-inbox-summary"),
);

const EMPTY_BOUNDED_LIVE_STATE: BoundedFleetLiveState = {
  liveMachineIds: [],
  threads: [],
};

const EMPTY_BOUNDED_LIVE_STATE_ATOM = Atom.make<BoundedFleetLiveState>(
  EMPTY_BOUNDED_LIVE_STATE,
).pipe(Atom.withLabel("mobile-fleet:empty-bounded-live-state"));

interface CachedFleetThread {
  readonly shell: EnvironmentThreadShell;
  readonly active: boolean;
  readonly key: string;
  readonly remoteNodeKey: string | null;
}

/** What a thread adds to machine summaries (fleetModel computeFleetActivityCounts, buildFleetMachineSummaries). */
function buildCachedFleetThread(
  environmentId: EnvironmentId,
  thread: OrchestrationV2ThreadShell,
): CachedFleetThread {
  const shell = presentThreadShell(environmentId, thread);
  const machine = shell.source.remoteMachine;
  const activity = isFleetThreadWaiting(shell) ? "w" : isFleetThreadWorking(shell) ? "r" : "-";
  const active = activity !== "-";
  const remoteNodeKey = machine ? `${String(environmentId)}\0${machine.nodeId}` : null;
  const key = active
    ? `${String(environmentId)}\0${String(shell.id)}\0${activity}\0${machine ? `${machine.nodeId}\0${machine.name}` : ""}`
    : machine
      ? `remote\0${String(environmentId)}\0${machine.nodeId}\0${machine.name}`
      : "";
  return { shell, active, key, remoteNodeKey };
}

/**
 * On GOAT 2 the live machine is the home host, whose thread index holds every linked machine's threads: presenting
 * each of them again on every card change and re-rendering the machine pill cost O(threads) per change, the largest
 * single cost in the 25-machine fixture (PERF fleet). Each source row is presented and classified once in a WeakMap,
 * plain idle local threads are omitted, and the state is kept when no thread changed what a machine summary shows.
 */
export function createBoundedFleetThreadShellsAtom(deps: {
  readonly liveMachineIdsAtom: Atom.Atom<ReadonlyArray<EnvironmentId>>;
  readonly environmentThreadIndexAtom: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>>;
  readonly maxLiveMachines?: number;
}): Atom.Atom<BoundedFleetLiveState> {
  const cap = Math.max(1, Math.floor(deps.maxLiveMachines ?? MAX_LIVE_MACHINES));
  const presented = new Map<
    EnvironmentId,
    WeakMap<OrchestrationV2ThreadShell, CachedFleetThread>
  >();
  let previous: BoundedFleetLiveState | null = null;
  let previousKeys: ReadonlyArray<string> = [];
  return Atom.make((get): BoundedFleetLiveState => {
    const rawIds = get(deps.liveMachineIdsAtom);
    const liveMachineIds = Array.isArray(rawIds) ? rawIds.slice(0, cap) : [];
    const threads: Array<EnvironmentThreadShell> = [];
    const keys: Array<string> = [];
    const activeRemoteNodes = new Set<string>();
    const remoteFallback = new Map<string, CachedFleetThread>();
    for (const environmentId of liveMachineIds) {
      const index = get(deps.environmentThreadIndexAtom(environmentId));
      if (index instanceof Map || (index && typeof index.values === "function")) {
        let cache = presented.get(environmentId);
        if (cache === undefined) presented.set(environmentId, (cache = new WeakMap()));
        for (const thread of index.values()) {
          let entry = cache.get(thread);
          if (entry === undefined) {
            entry = buildCachedFleetThread(environmentId, thread);
            cache.set(thread, entry);
          }
          if (entry.active) {
            threads.push(entry.shell);
            keys.push(entry.key);
            if (entry.remoteNodeKey !== null) activeRemoteNodes.add(entry.remoteNodeKey);
          } else if (entry.remoteNodeKey !== null && !remoteFallback.has(entry.remoteNodeKey)) {
            remoteFallback.set(entry.remoteNodeKey, entry);
          }
        }
      }
    }
    for (const [remoteNodeKey, entry] of remoteFallback) {
      if (!activeRemoteNodes.has(remoteNodeKey)) {
        threads.push(entry.shell);
        keys.push(entry.key);
      }
    }
    for (const environmentId of presented.keys()) {
      if (!liveMachineIds.includes(environmentId)) presented.delete(environmentId);
    }
    keys.sort();
    if (
      previous !== null &&
      previous.liveMachineIds.length === liveMachineIds.length &&
      previous.liveMachineIds.every((id, i) => id === liveMachineIds[i]) &&
      previousKeys.length === keys.length &&
      previousKeys.every((key, i) => key === keys[i])
    ) {
      return previous;
    }
    previous = { liveMachineIds, threads };
    previousKeys = keys;
    return previous;
  }).pipe(Atom.withLabel("mobile-fleet:bounded-live-thread-shells"));
}

let cachedLiveIdsSource: unknown = null;
let cachedIndexSource: unknown = null;
let cachedBoundedLiveAtom: Atom.Atom<BoundedFleetLiveState> | null = null;

function resolveSummaryAtom(): Atom.Atom<InboxSummaryLike> {
  try {
    return (
      (ThreadsState.decisionInbox?.summaryAtom as Atom.Atom<InboxSummaryLike> | undefined) ??
      EMPTY_INBOX_SUMMARY_ATOM
    );
  } catch {
    return EMPTY_INBOX_SUMMARY_ATOM;
  }
}

/**
 * Resolves a single shared bounded atom reading only the `<= MAX_LIVE_MACHINES` live
 * machines via `environmentThreadIndexAtom(envId)` — never subscribing to the unbounded
 * global `environmentThreadShells.threadShellsAtom` fan-in.
 */
function resolveBoundedLiveStateAtom(): Atom.Atom<BoundedFleetLiveState> {
  try {
    const liveIdsAtom = ThreadsState.steadyLiveMachineIdsAtom as
      | Atom.Atom<ReadonlyArray<EnvironmentId>>
      | undefined;
    const indexAtomFn = ThreadsState.environmentThreadShells?.environmentThreadIndexAtom as
      | ((
          environmentId: EnvironmentId,
        ) => Atom.Atom<ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>>)
      | undefined;

    if (!liveIdsAtom || typeof indexAtomFn !== "function") {
      return EMPTY_BOUNDED_LIVE_STATE_ATOM;
    }

    if (
      cachedBoundedLiveAtom !== null &&
      cachedLiveIdsSource === liveIdsAtom &&
      cachedIndexSource === indexAtomFn
    ) {
      return cachedBoundedLiveAtom;
    }

    cachedLiveIdsSource = liveIdsAtom;
    cachedIndexSource = indexAtomFn;
    cachedBoundedLiveAtom = createBoundedFleetThreadShellsAtom({
      liveMachineIdsAtom: liveIdsAtom,
      environmentThreadIndexAtom: indexAtomFn,
      maxLiveMachines: MAX_LIVE_MACHINES,
    });
    return cachedBoundedLiveAtom;
  } catch {
    return EMPTY_BOUNDED_LIVE_STATE_ATOM;
  }
}

const EMPTY_INBOX_REFS: ReadonlyArray<ScopedThreadRef> = [];

function normalizeBoundedLiveState(value: unknown): BoundedFleetLiveState {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return EMPTY_BOUNDED_LIVE_STATE;
  }
  const record = value as Record<string, unknown>;
  const hasValidIds =
    Array.isArray(record.liveMachineIds) && record.liveMachineIds.length <= MAX_LIVE_MACHINES;
  const hasValidThreads = Array.isArray(record.threads);
  if (hasValidIds && hasValidThreads) {
    return value as BoundedFleetLiveState;
  }
  const liveMachineIds = Array.isArray(record.liveMachineIds)
    ? (record.liveMachineIds as ReadonlyArray<EnvironmentId>).slice(0, MAX_LIVE_MACHINES)
    : EMPTY_BOUNDED_LIVE_STATE.liveMachineIds;
  const threads = hasValidThreads
    ? (record.threads as ReadonlyArray<EnvironmentThreadShell>)
    : EMPTY_BOUNDED_LIVE_STATE.threads;
  return { liveMachineIds, threads };
}

const EMPTY_HOT_SHELL_SNAPSHOT_ATOM = Atom.make<HotShellSnapshot | null>(null).pipe(
  Atom.withLabel("mobile-fleet:empty-hot-shell-snapshot"),
);

let cachedHotShellSource: unknown = null;
let cachedHotShellCountsAtom: Atom.Atom<HotShellSnapshot | null> | null = null;

function sameHotShellMachineCounts(
  left: HotShellSnapshot | null,
  right: HotShellSnapshot | null,
): boolean {
  if (left === right) return true;
  const leftMachines = left?.machines;
  const rightMachines = right?.machines;
  if (!leftMachines || !rightMachines) {
    return (leftMachines?.length ?? 0) === 0 && (rightMachines?.length ?? 0) === 0;
  }
  if (leftMachines.length !== rightMachines.length) return false;
  for (let i = 0; i < leftMachines.length; i += 1) {
    const a = leftMachines[i];
    const b = rightMachines[i];
    if (!a || !b || a.id !== b.id || a.waiting !== b.waiting || a.running !== b.running) {
      return false;
    }
  }
  return true;
}

function resolveHotShellSnapshotAtom(): Atom.Atom<HotShellSnapshot | null> {
  try {
    const source = ThreadsState.hotShellSnapshotAtom as Atom.Atom<HotShellSnapshot | null> | undefined;
    if (!source) return EMPTY_HOT_SHELL_SNAPSHOT_ATOM;
    if (!Atom.isAtom(source)) return source;
    if (cachedHotShellCountsAtom !== null && cachedHotShellSource === source) {
      return cachedHotShellCountsAtom;
    }
    cachedHotShellSource = source;
    cachedHotShellCountsAtom = Atom.make((get) => get(source)).pipe(
      Atom.withEquality(sameHotShellMachineCounts),
      Atom.withLabel("mobile-fleet:hot-shell-machine-counts"),
    );
    return cachedHotShellCountsAtom;
  } catch {
    return EMPTY_HOT_SHELL_SNAPSHOT_ATOM;
  }
}

/**
 * Merges compact cached waiting/running summaries from the L1 hot-shell snapshot into
 * non-live machines (`machines 4..30`) while leaving live machines (`<= MAX_LIVE_MACHINES`)
 * driven strictly by their live per-machine thread indexes and `decisionInbox.summaryAtom`.
 */
export function applyHotShellSummariesToNonLiveMachines(
  summaries: ReadonlyArray<FleetMachineSummary>,
  options: {
    readonly liveMachineIds: ReadonlySet<string>;
    readonly hotShellSnapshot: HotShellSnapshot | null;
    /** Machines answered authoritatively by Rust `shell_summary` (even when count is 0). */
    readonly rustCountedIds?: ReadonlySet<string> | ReadonlyMap<string, unknown>;
  },
): ReadonlyArray<FleetMachineSummary> {
  const cachedMachines = options.hotShellSnapshot?.machines;
  if (!cachedMachines || cachedMachines.length === 0) {
    return summaries;
  }
  const cachedById = new Map<string, CompactMachineSummary>();
  for (const machine of cachedMachines) {
    cachedById.set(machine.id, machine);
  }
  let changed = false;
  const merged = summaries.map((summary) => {
    const id = String(summary.environmentId);
    // Switched Off on its hub (#4778) or authoritatively counted by Rust `shell_summary`:
    // never overwrite confirmed zero counts with stale hot-shell snapshots.
    if (
      options.liveMachineIds.has(id) ||
      summary.hostCounted ||
      summary.status === "switched_off" ||
      options.rustCountedIds?.has(id) === true
    ) {
      return summary;
    }
    const cached = cachedById.get(id);
    if (!cached) {
      return summary;
    }
    // Live decisionInbox refs win whenever present; fall back to cached waiting count only when
    // no live waiting refs exist yet for this non-live machine.
    const nextWaiting = summary.waitingCount > 0 ? summary.waitingCount : cached.waiting;
    const nextRunning = summary.runningCount > 0 ? summary.runningCount : cached.running;
    if (nextWaiting === summary.waitingCount && nextRunning === summary.runningCount) {
      return summary;
    }
    changed = true;
    return {
      ...summary,
      waitingCount: nextWaiting,
      runningCount: nextRunning,
    };
  });
  return changed ? merged : summaries;
}

/**
 * Reads lightweight waiting refs across all machines from `decisionInbox.summaryAtom`
 * and bounded live thread shells strictly for the `<= MAX_LIVE_MACHINES` active machines.
 */
export function useFleetActivitySource(visible = true): {
  readonly inboxRefs: ReadonlyArray<ScopedThreadRef>;
  readonly liveMachineIds: ReadonlyArray<EnvironmentId>;
  readonly threads: ReadonlyArray<EnvironmentThreadShell>;
} {
  const summaryAtom = resolveSummaryAtom();
  const boundedLiveAtom = resolveBoundedLiveStateAtom();

  const summary = useAtomValueWhileVisible(summaryAtom, visible) as InboxSummaryLike | null | undefined;
  const rawBounded = useAtomValueWhileVisible(boundedLiveAtom, visible) as unknown;
  const bounded = normalizeBoundedLiveState(rawBounded);

  return {
    inboxRefs: Array.isArray(summary?.refs) ? summary.refs : EMPTY_INBOX_REFS,
    liveMachineIds: bounded.liveMachineIds,
    threads: bounded.threads,
  };
}

export interface UseFleetMachinesOptions {
  /** Override the environment list (defaults to `useWorkspaceState().environments`). */
  readonly environments?: ReadonlyArray<FleetEnvironmentInput>;
  /** Additional waiting refs (e.g. from Inbox's live queue or BotsTab's live items). */
  readonly extraInboxRefs?: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly threadId: string;
  }>;
  /** Additional thread shells (e.g. from steady navigation shells). */
  readonly extraThreads?: ReadonlyArray<FleetThreadActivityLike>;
  /** Environments known to be unreachable in the current screen (forced to `"offline"`). */
  readonly offlineEnvironmentIds?: ReadonlySet<string>;
  /** Optional L1 hot-shell snapshot override for non-live machine compact summaries. */
  readonly hotShellSnapshot?: HotShellSnapshot | null;
  /** Optional visibility override (defaults to active native tab & primary column visibility). */
  readonly visible?: boolean;
}

/**
 * Plane ① counters for the session's fleet machines (FLEET-P1-CLIENT-MONOTONIC-COUNTERS): each host work update goes
 * through the monotonic reducer, so an out-of-order frame never regresses a machine's counts. `applied` holds the
 * work objects already reduced, so a re-render does not count as a new arrival.
 */
export interface FleetHostCounters {
  readonly store: MachineCounterStore;
  readonly applied: WeakSet<object>;
}

export function createFleetHostCounters(): FleetHostCounters {
  return { store: createMachineCounterStore(), applied: new WeakSet() };
}

const sessionFleetHostCounters = createFleetHostCounters();

function hostCountsOf(counts: MachineThreadCounts): FleetHostCounts {
  const { attention, ...rest } = counts;
  return { ...rest, waiting: attention };
}

/**
 * Lists the fleet's remote machines as environments and gives each machine the host counts from its `work`, the
 * paired host's own row included. Every work update passes the monotonic reducer once; keys of machines no snapshot
 * lists any more are dropped from the counter store.
 */
export function fleetSnapshotEnvironments(
  environments: ReadonlyArray<FleetEnvironmentInput>,
  fleetSnapshots: ReadonlyArray<MobileFleetSnapshot>,
  counters: FleetHostCounters = sessionFleetHostCounters,
  nowMs: number = Date.now(),
  pruneCounters = true,
): ReadonlyArray<FleetEnvironmentInput> {
  if (pruneCounters) {
    const listedKeys = new Set<string>();
    for (const snapshot of fleetSnapshots) {
      for (const { status } of snapshot.machines) {
        listedKeys.add(
          status.machine.nodeId === snapshot.localNodeId
            ? snapshot.environmentId
            : String(remoteMachineKey(snapshot.environmentId as EnvironmentId, status.machine.nodeId)),
        );
      }
    }
    for (const [key] of [...counters.store.entries()]) {
      if (!listedKeys.has(key)) counters.store.delete(key);
    }
  }
  const hostCountsFor = (key: string, machine: MobileFleetSnapshot["machines"][number]): FleetHostCounts | undefined => {
    const { status, work } = machine;
    if (!work) return undefined;
    const held = counters.applied.has(work) ? counters.store.get(key) : undefined;
    const entry =
      held ??
      counters.store.apply(key, {
        nodeId: status.machine.nodeId,
        counts: machineCountsOfWork(work),
        receivedAtMs: nowMs,
        offline: !fleetMachineOnline(status),
      });
    counters.applied.add(work);
    return hostCountsOf(entry.counts);
  };
  const remoteEnvironments: FleetEnvironmentInput[] = [];
  const localHostCounts = new Map<string, FleetHostCounts>();
  // A machine its hub hides (#4438) leaves the phone's machine list and pickers too.
  const hiddenKeys = new Set<string>();
  const envById = new Map<string, FleetEnvironmentInput>();
  for (const env of environments) {
    const key = String(env.environmentId);
    if (!envById.has(key)) {
      envById.set(key, env);
    }
  }
  for (const snapshot of fleetSnapshots) {
    const transport = envById.get(snapshot.environmentId);
    if (!transport) continue;
    for (const machine of snapshot.machines) {
      const { status } = machine;
      if (status.machine.nodeId === snapshot.localNodeId) {
        const own = hostCountsFor(snapshot.environmentId, machine);
        if (own) localHostCounts.set(snapshot.environmentId, own);
        continue;
      }
      const environmentId = remoteMachineKey(transport.environmentId, status.machine.nodeId);
      if (status.hidden === true) {
        hiddenKeys.add(String(environmentId));
        continue;
      }
      // Switched Off on its hub (#4778): its work is from before the switch, so the phone shows none of it.
      const switchedOff = fleetMachineState(status) === "switched_off";
      const counted = hostCountsFor(String(environmentId), machine);
      const hostCounts = switchedOff ? undefined : counted;
      remoteEnvironments.push({
        environmentId,
        label: status.machine.name,
        connectionState: switchedOff ? "switched_off" : status.state === "online" ? "connected" : "disconnected",
        isEnabled: transport.isEnabled,
        ...(hostCounts ? { hostCounts } : {}),
      });
    }
  }
  const fleetById = new Map(remoteEnvironments.map((env) => [env.environmentId, env]));
  return mergeFleetEnvironmentInputs([environments, remoteEnvironments]).filter((env) => !hiddenKeys.has(String(env.environmentId))).map((env) => {
    const remote = fleetById.get(env.environmentId);
    if (remote) return remote;
    const own = localHostCounts.get(String(env.environmentId));
    return own ? { ...env, hostCounts: own } : env;
  });
}

interface SavedPeer {
  readonly nodeId: string;
  readonly name: string;
  readonly off: boolean;
}
const recordedGeneration = new WeakMap<MobileFleetSnapshot, string>();
const savedMembership = new Map<string, { generation: string; value: string }>();
const reportCacheFailure = () => console.warn("Could not access the saved machine list.");
const EMPTY_ENVIRONMENT_IDS: ReadonlyArray<EnvironmentId> = [];

function sameSavedPeers(
  left: readonly SavedPeer[] | undefined,
  right: readonly SavedPeer[],
): boolean {
  if (left === right) return true;
  if (left === undefined || left.length !== right.length) return false;
  for (let i = 0; i < left.length; i += 1) {
    const a = left[i];
    const b = right[i];
    if (!a || !b || a.nodeId !== b.nodeId || a.name !== b.name || a.off !== b.off) {
      return false;
    }
  }
  return true;
}

function sameRelevantFleetMachine(
  left: MobileFleetSnapshot["machines"][number],
  right: MobileFleetSnapshot["machines"][number],
): boolean {
  if (left === right) return true;
  const a = left.status;
  const b = right.status;
  if (
    a.machine.nodeId !== b.machine.nodeId ||
    a.machine.name !== b.machine.name ||
    a.state !== b.state ||
    fleetMachineState(a) !== fleetMachineState(b) ||
    fleetMachineOnline(a) !== fleetMachineOnline(b) ||
    (a.hidden === true) !== (b.hidden === true)
  ) {
    return false;
  }
  const leftWork = left.work;
  const rightWork = right.work;
  if (leftWork === rightWork) return true;
  if (leftWork === undefined || rightWork === undefined) return false;
  return (
    leftWork.running === rightWork.running &&
    leftWork.attention === rightWork.attention &&
    sameThreadCounters(leftWork.counters, rightWork.counters)
  );
}

function sameRelevantFleetSnapshots(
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
      if (!leftMachine || !rightMachine || !sameRelevantFleetMachine(leftMachine, rightMachine)) {
        return false;
      }
    }
  }
  return true;
}

let lastRawFleetSnapshots: ReadonlyArray<MobileFleetSnapshot> | null = null;
let lastRawFleetSnapshotsLength = -1;
let lastRelevantFleetSnapshots: ReadonlyArray<MobileFleetSnapshot> = [];

/**
 * Projects `getMobileFleetSnapshots()` ignoring fields `useFleetMachines` never reads (`liveHeads`,
 * `sample`, `lastSeenAt`, `path`, `version`, `cached`) so live-head churn across online machines
 * never wakes machine-summary consumers while preserving all status, hidden, switched_off, and
 * Plane ① counter fields verbatim.
 */
function getFleetMachineSnapshots(): ReadonlyArray<MobileFleetSnapshot> {
  const raw = getMobileFleetSnapshots();
  if (raw === lastRawFleetSnapshots && raw.length === lastRawFleetSnapshotsLength) {
    return lastRelevantFleetSnapshots;
  }
  lastRawFleetSnapshots = raw;
  lastRawFleetSnapshotsLength = raw.length;
  if (sameRelevantFleetSnapshots(lastRelevantFleetSnapshots, raw)) {
    return lastRelevantFleetSnapshots;
  }
  lastRelevantFleetSnapshots = raw;
  return raw;
}

interface FleetVisibilityPauseState {
  readonly visible: boolean;
  readonly paused: boolean;
}

function readFleetVisibilityPauseState(visible: boolean): FleetVisibilityPauseState {
  return {
    visible,
    paused: visible && foregroundResumeCoordinator.isBackgroundRenderPaused(),
  };
}

const NOOP_UNSUBSCRIBE = () => undefined;

function useFleetSubscriptionActive(visible: boolean): boolean {
  const [pauseState, setPauseState] = useState<FleetVisibilityPauseState>(() =>
    readFleetVisibilityPauseState(visible),
  );
  const effectivePauseState =
    pauseState.visible !== visible ? readFleetVisibilityPauseState(visible) : pauseState;
  if (effectivePauseState !== pauseState) {
    setPauseState(effectivePauseState);
  }

  // oxlint-disable-next-line goat/react-effect-budget -- pauses fleet subscriptions while hidden or backgrounded; unfreezes on afterPaint via startTransition
  useEffect(() => {
    if (!visible) return;
    const sync = () => {
      const nextPaused = foregroundResumeCoordinator.isBackgroundRenderPaused();
      if (nextPaused) {
        setPauseState((prev) =>
          prev.visible && prev.paused ? prev : { visible: true, paused: true },
        );
      } else {
        startTransition(() => {
          setPauseState((prev) =>
            prev.visible && !prev.paused ? prev : { visible: true, paused: false },
          );
        });
      }
    };
    sync();
    return foregroundResumeCoordinator.subscribeBackgroundRenderPaused(sync);
  }, [visible]);

  return visible && !effectivePauseState.paused;
}

function useVisibleFleetSnapshots(active: boolean): ReadonlyArray<MobileFleetSnapshot> {
  const held = useRef<ReadonlyArray<MobileFleetSnapshot> | null>(null);
  const subscribe = useCallback(
    (onChange: () => void) =>
      active ? subscribeMobileFleetSnapshots(onChange) : NOOP_UNSUBSCRIBE,
    [active],
  );
  const getSnapshot = () => {
    if (active || held.current === null) {
      held.current = getFleetMachineSnapshots();
    }
    return held.current;
  };
  return useSyncExternalStore(subscribe, getSnapshot, getFleetMachineSnapshots);
}

const FALLBACK_PRIMARY_COLUMN_CONTEXT = createContext<{ readonly presented: boolean } | null>(null);
const FALLBACK_TAB_ACTIVITY_CONTEXT = createContext<{ readonly active: boolean } | null>(null);
const PRIMARY_COLUMN_CONTEXT =
  V5WorkspaceContext.NativePrimaryColumnContext ?? FALLBACK_PRIMARY_COLUMN_CONTEXT;
const TAB_ACTIVITY_CONTEXT =
  V5WorkspaceContext.NativeWorkspaceTabActivityContext ?? FALLBACK_TAB_ACTIVITY_CONTEXT;

function readWorkspaceViewAtom(): Atom.Atom<{ readonly environments: ReadonlyArray<WorkspaceEnvironment> }> | null {
  try {
    const candidate = WorkspaceState.workspaceViewAtom;
    return Atom.isAtom(candidate) ? candidate : null;
  } catch {
    return null;
  }
}

const WORKSPACE_VIEW_ATOM = readWorkspaceViewAtom();
const WORKSPACE_ENVIRONMENTS_ATOM =
  WORKSPACE_VIEW_ATOM === null
    ? null
    : Atom.make((get) => get(WORKSPACE_VIEW_ATOM).environments).pipe(
        Atom.withLabel("mobile-fleet:workspace-environments"),
      );

const useFleetWorkspaceEnvironments: (active: boolean) => ReadonlyArray<WorkspaceEnvironment> =
  WORKSPACE_ENVIRONMENTS_ATOM !== null
    ? function useFleetWorkspaceEnvironmentsFromAtom(active: boolean) {
        return useAtomValueWhileVisible(WORKSPACE_ENVIRONMENTS_ATOM, active);
      }
    : function useFleetWorkspaceEnvironmentsFromHook(active: boolean) {
        return WorkspaceState.useWorkspaceState(active).environments;
      };

function mapWorkspaceEnvironments(
  environments: ReadonlyArray<WorkspaceEnvironment>,
): ReadonlyArray<FleetEnvironmentInput> {
  return environments.map((env) => ({
    environmentId: env.environmentId,
    label: env.environmentLabel,
    connectionState: env.connectionState,
    isEnabled: env.isEnabled,
    displayUrl: env.displayUrl,
  }));
}

interface DeriveFleetMachineSummariesInput {
  readonly active: boolean;
  readonly environments: ReadonlyArray<FleetEnvironmentInput>;
  readonly fleetSnapshots: ReadonlyArray<MobileFleetSnapshot>;
  readonly known: ReadonlySet<string>;
  readonly cached: ReadonlyArray<FleetEnvironmentInput>;
  readonly inboxRefs: ReadonlyArray<ScopedThreadRef>;
  readonly extraInboxRefs?: ReadonlyArray<{
    readonly environmentId: EnvironmentId;
    readonly threadId: string;
  }>;
  readonly threads: ReadonlyArray<EnvironmentThreadShell>;
  readonly extraThreads?: ReadonlyArray<FleetThreadActivityLike>;
  readonly offlineEnvironmentIds?: ReadonlySet<string>;
  readonly liveMachineIds: ReadonlyArray<EnvironmentId>;
  readonly hotShellSnapshot: HotShellSnapshot | null;
  readonly rustMachineCounts: RustShellMachineCountsSummary;
}

function deriveFleetMachineSummaries(
  input: DeriveFleetMachineSummariesInput,
): ReadonlyArray<FleetMachineSummary> {
  const activity: FleetActivityInput = {
    inboxRefs: input.extraInboxRefs
      ? [...input.inboxRefs, ...input.extraInboxRefs]
      : input.inboxRefs,
    threads: input.extraThreads
      ? [...input.threads, ...input.extraThreads]
      : input.threads,
    offlineEnvironmentIds: input.offlineEnvironmentIds,
  };
  const listed = [
    ...fleetSnapshotEnvironments(
      input.environments,
      input.fleetSnapshots,
      sessionFleetHostCounters,
      Date.now(),
      input.active,
    ),
    ...input.cached,
  ];
  const members = new Set(listed.map((env) => env.environmentId));
  const baseSummaries = buildFleetMachineSummaries(listed, activity).filter((row) => {
    const remote = parseRemoteMachineKey(row.environmentId);
    return !remote || !input.known.has(remote.environmentId) || members.has(row.environmentId);
  });
  const liveMachineIdSet = new Set<string>(input.liveMachineIds.map(String));
  const withRustCounts = applyRustShellMachineCountsToSummaries(baseSummaries, {
    liveMachineIds: liveMachineIdSet,
    rustMachineCounts: input.rustMachineCounts,
  });
  return applyHotShellSummariesToNonLiveMachines(withRustCounts, {
    liveMachineIds: liveMachineIdSet,
    hotShellSnapshot: input.hotShellSnapshot,
    rustCountedIds: input.rustMachineCounts.byMachine,
  });
}

/** A cached peer supplies a label only. The first host answer replaces the whole membership, even when empty. */
function usePeerLabels(
  environments: readonly FleetEnvironmentInput[],
  snapshots: readonly MobileFleetSnapshot[],
  active: boolean,
) {
  const ids = useMemo(
    () =>
      environments
        .filter(
          (env) =>
            env.isEnabled !== false &&
            !parseRemoteMachineKey(env.environmentId) &&
            env.connectionState !== "error" &&
            env.connectionState !== "unsupported",
        )
        .map((env) => env.environmentId)
        .sort(),
    [environments],
  );
  // While paused/hidden, pass an empty list so display-cache revocations never wake a frozen consumer
  // with stale snapshots; on reveal/resume, `scope`, `snapshots`, and `environments` all unfreeze together.
  const scope = useDisplayGenerations(active ? ids : EMPTY_ENVIRONMENT_IDS);
  const [held, setHeld] = useState<{ scope: string; peers: Map<string, readonly SavedPeer[]> } | null>(null);
  // Mirror of committed peer membership read/written strictly inside effects so unchanged fleet frames
  // skip scheduling `setHeld` altogether (React 19 still invokes the component body for functional updaters).
  const heldRef = useRef<{ scope: string; peers: Map<string, readonly SavedPeer[]> } | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Read only the encrypted membership of the selected transports.
  useEffect(() => {
    if (!active) return;
    const store = displayStore;
    if (!store) return;
    let mounted = true;
    for (const [id] of JSON.parse(scope) as [string, string][]) {
      void store.read(id, "fleet").then((raw) => {
        if (!mounted || raw === null) return;
        const rows = JSON.parse(raw) as SavedPeer[];
        const current = heldRef.current;
        if (current?.scope === scope && current.peers.has(id)) return;
        const nextPeers = new Map(current?.scope === scope ? current.peers : []);
        nextPeers.set(id, rows);
        const nextState = { scope, peers: nextPeers };
        heldRef.current = nextState;
        setHeld(nextState);
      }).catch(reportCacheFailure);
    }
    return () => { mounted = false; };
  }, [active, scope]);
  // oxlint-disable-next-line goat/react-effect-budget -- Keep membership independent of socket lifetime, never its live work or actions.
  useEffect(() => {
    if (!active) return;
    const entries = new Map<string, readonly SavedPeer[]>();
    const allowed = new Set((JSON.parse(scope) as [string, string][]).map(([id]) => id));
    for (const snapshot of snapshots) {
      const id = snapshot.environmentId;
      if (!allowed.has(id)) continue;
      const rows = snapshot.machines.flatMap(({ status }) =>
        status.hidden || status.machine.nodeId === snapshot.localNodeId ? [] :
          [{ nodeId: status.machine.nodeId, name: status.machine.name, off: fleetMachineState(status) === "switched_off" }],
      );
      entries.set(id, rows);
      if (displayStore) {
        const generation = displayStore.generation(id);
        if (recordedGeneration.get(snapshot) !== generation) {
          recordedGeneration.set(snapshot, generation);
          const saved = savedMembership.get(id);
          const value = JSON.stringify(rows);
          if (saved?.generation !== generation || saved.value !== value) {
            savedMembership.set(id, { generation, value });
            void displayStore.write(id, "fleet", value).catch(() => {
              savedMembership.delete(id);
              recordedGeneration.delete(snapshot);
              reportCacheFailure();
            });
          }
        }
      }
    }
    if (entries.size > 0) {
      const current = heldRef.current;
      if (current !== null && current.scope === scope) {
        let changed = false;
        for (const [id, rows] of entries) {
          if (!sameSavedPeers(current.peers.get(id), rows)) {
            changed = true;
            break;
          }
        }
        if (!changed) return;
      }
      const nextPeers = new Map([...(current?.scope === scope ? current.peers : []), ...entries]);
      const nextState = { scope, peers: nextPeers };
      heldRef.current = nextState;
      setHeld(nextState);
    }
  }, [active, scope, snapshots]);
  const known = useMemo(() => new Set(snapshots.map((item) => item.environmentId)), [snapshots]);
  const cached = useMemo(() => {
    const nextCached: FleetEnvironmentInput[] = [];
    const seen = new Set(known);
    if (active && held?.scope === scope) {
      for (const id of ids) {
        const peers = held.peers.get(id);
        if (!peers || seen.has(id)) continue;
        seen.add(id);
        for (const peer of peers) {
          nextCached.push({
            environmentId: remoteMachineKey(id, peer.nodeId),
            label: peer.name,
            connectionState: peer.off ? "switched_off" : "offline",
          });
        }
      }
    }
    return { known: seen, cached: nextCached };
  }, [active, held, ids, known, scope]);
  return cached;
}

/**
 * Reusable Fleet Machine summary hook computing bounded `waitingCount` and `runningCount`
 * from `decisionInbox.summaryAtom`, `<= MAX_LIVE_MACHINES` per-machine thread indexes, and
 * compact cached hot-shell summaries for non-live machines.
 */
export function useFleetMachines(
  options?: UseFleetMachinesOptions,
): ReadonlyArray<FleetMachineSummary> {
  const primaryColumn = use(PRIMARY_COLUMN_CONTEXT);
  const tabActive = use(TAB_ACTIVITY_CONTEXT)?.active ?? true;
  const visible =
    options?.visible ??
    (primaryColumn !== null ? tabActive && primaryColumn.presented : tabActive);
  const active = useFleetSubscriptionActive(visible);
  const workspaceEnvironments = useFleetWorkspaceEnvironments(
    visible && options?.environments === undefined,
  );
  const source = useFleetActivitySource(visible);
  const rustMachineCounts = useRustShellMachineCounts(visible);
  const reactiveHotShellSnapshot = useAtomValueWhileVisible(
    resolveHotShellSnapshotAtom(),
    visible && options?.hotShellSnapshot === undefined,
  );
  const fleetSnapshots = useVisibleFleetSnapshots(active);

  const optionEnvironments = options?.environments;
  const environments: ReadonlyArray<FleetEnvironmentInput> = useMemo(
    () => optionEnvironments ?? mapWorkspaceEnvironments(workspaceEnvironments),
    [optionEnvironments, workspaceEnvironments],
  );

  const { known, cached } = usePeerLabels(environments, fleetSnapshots, active);
  const hotShellSnapshot =
    options?.hotShellSnapshot !== undefined
      ? options.hotShellSnapshot
      : reactiveHotShellSnapshot;
  const extraInboxRefs = options?.extraInboxRefs;
  const extraThreads = options?.extraThreads;
  const offlineEnvironmentIds = options?.offlineEnvironmentIds;
  const inboxRefs = source.inboxRefs;
  const threads = source.threads;
  const liveMachineIds = source.liveMachineIds;

  return useMemo(
    () =>
      deriveFleetMachineSummaries({
        active,
        environments,
        fleetSnapshots,
        known,
        cached,
        inboxRefs,
        extraInboxRefs,
        threads,
        extraThreads,
        offlineEnvironmentIds,
        liveMachineIds,
        hotShellSnapshot,
        rustMachineCounts,
      }),
    [
      active,
      environments,
      fleetSnapshots,
      known,
      cached,
      inboxRefs,
      extraInboxRefs,
      threads,
      extraThreads,
      offlineEnvironmentIds,
      liveMachineIds,
      hotShellSnapshot,
      rustMachineCounts,
    ],
  );
}
