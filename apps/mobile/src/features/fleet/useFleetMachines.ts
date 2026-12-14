import { useAtomValue } from "@effect/atom-react";
import {
  getMobileFleetSnapshots,
  subscribeMobileFleetSnapshots,
  type MobileFleetSnapshot,
} from "@goat2/client/fleet-interest";
import { useEffect, useState, useSyncExternalStore } from "react";
import {
  createMachineCounterStore,
  fleetMachineOnline,
  fleetMachineState,
  machineCountsOfWork,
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

import type {
  CompactMachineSummary,
  HotShellSnapshot,
} from "../../persistence/hot-shell-store";
import { MAX_LIVE_MACHINES } from "../../state/steadyShells";
import * as ThreadsState from "../../state/threads";
import { useWorkspaceState } from "../../state/workspace";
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

/** What a thread adds to machine summaries (fleetModel computeFleetActivityCounts, buildFleetMachineSummaries). */
function fleetActivityKey(thread: EnvironmentThreadShell): string {
  const machine = thread.source.remoteMachine;
  const activity = isFleetThreadWaiting(thread) ? "w" : isFleetThreadWorking(thread) ? "r" : "-";
  return (
    String(thread.environmentId) + "\0" + String(thread.id) + "\0" + activity + "\0" +
    (machine ? machine.nodeId + "\0" + machine.name : "")
  );
}

/**
 * On GOAT 2 the live machine is the home host, whose thread index holds every linked machine's threads: presenting
 * each of them again on every card change and re-rendering the machine pill cost O(threads) per change, the largest
 * single cost in the 25-machine fixture (PERF fleet). Each source row is presented once, and the state is kept when no
 * thread changed what a machine summary shows.
 */
export function createBoundedFleetThreadShellsAtom(deps: {
  readonly liveMachineIdsAtom: Atom.Atom<ReadonlyArray<EnvironmentId>>;
  readonly environmentThreadIndexAtom: (
    environmentId: EnvironmentId,
  ) => Atom.Atom<ReadonlyMap<ThreadId, OrchestrationV2ThreadShell>>;
  readonly maxLiveMachines?: number;
}): Atom.Atom<BoundedFleetLiveState> {
  const cap = Math.max(1, Math.floor(deps.maxLiveMachines ?? MAX_LIVE_MACHINES));
  const presented = new Map<EnvironmentId, WeakMap<OrchestrationV2ThreadShell, EnvironmentThreadShell>>();
  let previous: BoundedFleetLiveState | null = null;
  let previousKeys: ReadonlyArray<string> = [];
  return Atom.make((get): BoundedFleetLiveState => {
    const rawIds = get(deps.liveMachineIdsAtom);
    const liveMachineIds = Array.isArray(rawIds) ? rawIds.slice(0, cap) : [];
    const threads: Array<EnvironmentThreadShell> = [];
    const keys: Array<string> = [];
    for (const environmentId of liveMachineIds) {
      const index = get(deps.environmentThreadIndexAtom(environmentId));
      if (index instanceof Map || (index && typeof index.values === "function")) {
        let cache = presented.get(environmentId);
        if (cache === undefined) presented.set(environmentId, (cache = new WeakMap()));
        for (const thread of index.values()) {
          let shell = cache.get(thread);
          if (shell === undefined) cache.set(thread, (shell = presentThreadShell(environmentId, thread)));
          threads.push(shell);
          keys.push(fleetActivityKey(shell));
        }
      }
    }
    for (const environmentId of presented.keys()) {
      if (!liveMachineIds.includes(environmentId)) presented.delete(environmentId);
    }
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

function normalizeBoundedLiveState(value: unknown): BoundedFleetLiveState {
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    return EMPTY_BOUNDED_LIVE_STATE;
  }
  const record = value as Record<string, unknown>;
  const liveMachineIds = Array.isArray(record.liveMachineIds)
    ? (record.liveMachineIds as ReadonlyArray<EnvironmentId>).slice(0, MAX_LIVE_MACHINES)
    : [];
  const threads = Array.isArray(record.threads)
    ? (record.threads as ReadonlyArray<EnvironmentThreadShell>)
    : [];
  return { liveMachineIds, threads };
}

const EMPTY_HOT_SHELL_SNAPSHOT_ATOM = Atom.make<HotShellSnapshot | null>(null).pipe(
  Atom.withLabel("mobile-fleet:empty-hot-shell-snapshot"),
);

function resolveHotShellSnapshotAtom(): Atom.Atom<HotShellSnapshot | null> {
  try {
    return (
      (ThreadsState.hotShellSnapshotAtom as Atom.Atom<HotShellSnapshot | null> | undefined) ??
      EMPTY_HOT_SHELL_SNAPSHOT_ATOM
    );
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
    // Switched Off on its hub (#4778): the cached counts are from before the switch, like its host's.
    if (options.liveMachineIds.has(id) || summary.hostCounted || summary.status === "switched_off") {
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
export function useFleetActivitySource(): {
  readonly inboxRefs: ReadonlyArray<ScopedThreadRef>;
  readonly liveMachineIds: ReadonlyArray<EnvironmentId>;
  readonly threads: ReadonlyArray<EnvironmentThreadShell>;
} {
  const summaryAtom = resolveSummaryAtom();
  const boundedLiveAtom = resolveBoundedLiveStateAtom();

  const summary = useAtomValue(summaryAtom) as InboxSummaryLike | null | undefined;
  const rawBounded = useAtomValue(boundedLiveAtom) as unknown;
  const bounded = normalizeBoundedLiveState(rawBounded);

  return {
    inboxRefs: Array.isArray(summary?.refs) ? summary.refs : [],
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
): ReadonlyArray<FleetEnvironmentInput> {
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
  for (const snapshot of fleetSnapshots) {
    const transport = environments.find((env) => String(env.environmentId) === snapshot.environmentId);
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
const recorded = new WeakSet<MobileFleetSnapshot>();
const savedMembership = new Map<string, { generation: string; value: string }>();
const reportCacheFailure = () => console.warn("Could not access the saved machine list.");

/** A cached peer supplies a label only. The first host answer replaces the whole membership, even when empty. */
function usePeerLabels(environments: readonly FleetEnvironmentInput[], snapshots: readonly MobileFleetSnapshot[]) {
  const ids = environments.filter((env) => env.isEnabled !== false && !parseRemoteMachineKey(env.environmentId) &&
    env.connectionState !== "error" && env.connectionState !== "unsupported").map((env) => env.environmentId).sort();
  const scope = useDisplayGenerations(ids);
  const [held, setHeld] = useState<{ scope: string; peers: Map<string, readonly SavedPeer[]> } | null>(null);
  // oxlint-disable-next-line goat/react-effect-budget -- Read only the encrypted membership of the selected transports.
  useEffect(() => {
    const store = displayStore;
    if (!store) return;
    let active = true;
    for (const [id] of JSON.parse(scope) as [string, string][]) {
      void store.read(id, "fleet").then((raw) => {
        if (!active || raw === null) return;
        const rows = JSON.parse(raw) as SavedPeer[];
        setHeld((previous) => {
          const peers = new Map(previous?.scope === scope ? previous.peers : []);
          if (peers.has(id)) return previous;
          return { scope, peers: peers.set(id, rows) };
        });
      }).catch(reportCacheFailure);
    }
    return () => { active = false; };
  }, [scope]);
  // oxlint-disable-next-line goat/react-effect-budget -- Keep membership independent of socket lifetime, never its live work or actions.
  useEffect(() => {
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
      if (displayStore && !recorded.has(snapshot)) {
        recorded.add(snapshot);
        const generation = displayStore.generation(id);
        const saved = savedMembership.get(id);
        const value = JSON.stringify(rows);
        if (saved?.generation !== generation || saved.value !== value) {
          savedMembership.set(id, { generation, value });
          void displayStore.write(id, "fleet", value).catch(() => {
            savedMembership.delete(id);
            reportCacheFailure();
          });
        }
      }
    }
    if (entries.size) setHeld((previous) => ({
      scope, peers: new Map([...(previous?.scope === scope ? previous.peers : []), ...entries]),
    }));
  }, [scope, snapshots]);
  const known = new Set(snapshots.map((item) => item.environmentId));
  const cached: FleetEnvironmentInput[] = [];
  if (held?.scope === scope) for (const id of ids) {
    const peers = held.peers.get(id);
    if (!peers || known.has(id)) continue;
    known.add(id);
    for (const peer of peers) cached.push({
      environmentId: remoteMachineKey(id, peer.nodeId), label: peer.name,
      connectionState: peer.off ? "switched_off" : "offline",
    });
  }
  return { known, cached };
}

/**
 * Reusable Fleet Machine summary hook computing bounded `waitingCount` and `runningCount`
 * from `decisionInbox.summaryAtom`, `<= MAX_LIVE_MACHINES` per-machine thread indexes, and
 * compact cached hot-shell summaries for non-live machines.
 */
export function useFleetMachines(
  options?: UseFleetMachinesOptions,
): ReadonlyArray<FleetMachineSummary> {
  const workspace = useWorkspaceState();
  const source = useFleetActivitySource();
  const reactiveHotShellSnapshot = useAtomValue(resolveHotShellSnapshotAtom());
  const fleetSnapshots = useSyncExternalStore(
    subscribeMobileFleetSnapshots,
    getMobileFleetSnapshots,
    getMobileFleetSnapshots,
  );

  const environments: ReadonlyArray<FleetEnvironmentInput> =
    options?.environments ??
    workspace.environments.map((env) => ({
      environmentId: env.environmentId,
      label: env.environmentLabel,
      connectionState: env.connectionState,
      isEnabled: env.isEnabled,
      displayUrl: env.displayUrl,
    }));

  const activity: FleetActivityInput = {
    inboxRefs: options?.extraInboxRefs
      ? [...source.inboxRefs, ...options.extraInboxRefs]
      : source.inboxRefs,
    threads: options?.extraThreads
      ? [...source.threads, ...options.extraThreads]
      : source.threads,
    offlineEnvironmentIds: options?.offlineEnvironmentIds,
  };

  const { known, cached } = usePeerLabels(environments, fleetSnapshots);
  const listed = [...fleetSnapshotEnvironments(environments, fleetSnapshots), ...cached];
  const members = new Set(listed.map((env) => env.environmentId));
  const baseSummaries = buildFleetMachineSummaries(listed, activity).filter((row) => {
    const remote = parseRemoteMachineKey(row.environmentId);
    return !remote || !known.has(remote.environmentId) || members.has(row.environmentId);
  });
  const liveMachineIdSet = new Set<string>(source.liveMachineIds.map(String));
  const hotShellSnapshot =
    options?.hotShellSnapshot !== undefined
      ? options.hotShellSnapshot
      : reactiveHotShellSnapshot;

  return applyHotShellSummariesToNonLiveMachines(baseSummaries, {
    liveMachineIds: liveMachineIdSet,
    hotShellSnapshot,
  });
}
