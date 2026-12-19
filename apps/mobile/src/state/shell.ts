import { resumeCacheBlocked } from "../connection/resumeCacheRetirement";
import {
  AVAILABLE_CONNECTION_STATE,
  presentConnectionState,
  type ConnectionCatalogEntry,
  type EnvironmentConnectionPhase,
  type SupervisorConnectionState,
} from "@goat2/client-runtime/connection";
import { enabledEnvironmentIds } from "@goat2/client-runtime/state/connections";
import { presentThreadShell, type EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
import type { EnvironmentConnectionSummary } from "@goat2/client-runtime/state/presentation";
import {
  createEnvironmentShellAtoms,
  createEnvironmentSnapshotAtom,
  createShellEnvironmentAtoms,
  EMPTY_SHELL_STATE,
  type EnvironmentShellState,
  type EnvironmentShellSummary,
} from "@goat2/client-runtime/state/shell";
import { useAtomValue } from "@effect/atom-react";
import {
  EnvironmentId,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type OrchestrationV2ShellSnapshot,
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity";

import { environmentCatalog } from "../connection/catalog";
import { storedHubIdAtom } from "./storedHubId";
import {
  defaultCoalescedCursorKvStore,
  registerAppBackgroundFlushHook,
} from "../connection/cursor-persistence";
import type { GovernedMachineRef } from "../connection/mobile-socket-governor";
import * as ConnectionRuntime from "../connection/runtime";
import {
  HOT_SHELL_MAX_MACHINES,
  HOT_SHELL_SCHEMA_VERSION,
  readHotShellSnapshotSync,
  readStoredHubEnvironmentIdSync,
  registerHotShellBackendInstalledHook,
  writeHotShellSnapshotAsync,
  writeHotShellSnapshotSync,
  type CompactMachineStatus,
  type CompactMachineSummary,
  type CompactRouteKind,
  type HotShellCardSummary,
  type HotShellKvStore,
  type HotShellSnapshot,
  type HotShellWriteResult,
} from "../persistence/hot-shell-store";
import { appAtomRegistry } from "./atom-registry";
import { foregroundResumeCoordinator } from "./foreground-resume-coordinator";
import { sameHotShellSnapshotContent } from "./hot-shell-snapshot-equality";
import {
  focusedMachineIdAtom,
  MAX_LIVE_MACHINES,
  pinnedMachineIdsAtom,
  recentMachineIdsAtom,
  recordMachineFocus,
  registerMachineFocusHandler,
  selectLiveEnvironmentIds,
  setFocusedMachine,
  togglePinnedMachine,
} from "./steadyShells";
import { threadOutboxManager } from "./thread-outbox";
import { composerDraftsAtom, composerDraftsLoadedAtom } from "./use-composer-drafts";

export {
  focusedMachineIdAtom,
  MAX_LIVE_MACHINES,
  pinnedMachineIdsAtom,
  recentMachineIdsAtom,
  recordMachineFocus,
  setFocusedMachine,
  togglePinnedMachine,
};

export const HOT_SHELL_PERSIST_THROTTLE_MS = 5_000;
export const HOT_SHELL_STREAMING_PERSIST_THROTTLE_MS = 15_000;
export const HOT_SHELL_RESUME_SETTLE_DELAY_MS = 1_000;

export const shellEnvironment = createShellEnvironmentAtoms(
  ConnectionRuntime.connectionAtomRuntime,
);
export const environmentShell = createEnvironmentShellAtoms(
  ConnectionRuntime.connectionAtomRuntime,
);
export const environmentSnapshotAtom = createEnvironmentSnapshotAtom(environmentShell.stateAtom);

registerMachineFocusHandler((environmentId) => {
  if (environmentId === null) {
    ConnectionRuntime.focusMobileMachine(null, null);
    return;
  }
  const catalog = appAtomRegistry.get(environmentCatalog.catalogValueAtom);
  const entry = catalog.entries.get(environmentId);
  const target = entry?.target;
  const nodeId =
    target !== undefined && "nodeId" in target && typeof target.nodeId === "string"
      ? target.nodeId
      : String(environmentId);
  const name = target?.label ?? String(environmentId);
  ConnectionRuntime.focusMobileMachine({ nodeId, name }, environmentId);
});

/**
 * Synchronous Frame-0 L1 hot-shell snapshot (0 awaits), updated whenever compact shell
 * snapshots are persisted or refreshed.
 */
export const hotShellSnapshotAtom = Atom.make<HotShellSnapshot | null>(
  readHotShellSnapshotSync(),
).pipe(Atom.keepAlive, Atom.withLabel("mobile-hot-shell-snapshot"));

export function refreshHotShellSnapshotAtom(
  registry: Pick<AtomRegistry.AtomRegistry, "set"> = appAtomRegistry,
): HotShellSnapshot | null {
  const snapshot = readHotShellSnapshotSync();
  registry.set(hotShellSnapshotAtom, snapshot);
  return snapshot;
}

registerHotShellBackendInstalledHook(() => {
  refreshHotShellSnapshotAtom();
});

const retiredSnapshots = new WeakSet<object>();

/** Drop a removed computer before the throttled writer can borrow its cards again. */
export function forgetHotShellMachine(id: EnvironmentId) {
  if (appAtomRegistry.get(liveMachineIdsAtom).includes(id)) {
    const snapshot = appAtomRegistry.get(environmentShell.stateValueAtom(id)).snapshot;
    if (Option.isSome(snapshot)) retiredSnapshots.add(snapshot.value);
  }
  const previous = appAtomRegistry.get(hotShellSnapshotAtom) ?? readHotShellSnapshotSync();
  if (!previous) return;
  const machines = previous.machines.filter((machine) => machine.id !== id);
  const cursors = { ...previous.cursors };
  delete cursors[id];
  const snapshot: HotShellSnapshot = {
    ...previous,
    machines,
    cursors,
    cards: previous.cards.filter((card) => card.environmentId !== id),
    pinnedBots: previous.pinnedBots.filter((bot) => bot.environmentId !== id),
    activeMachineId: previous.activeMachineId === id ? null : previous.activeMachineId,
    inboxCounts: {
      needsYou: machines.reduce((total, machine) => total + machine.waiting, 0),
      unread: machines.reduce((total, machine) => total + machine.unread, 0),
      pendingApprovals: 0,
    },
  };
  appAtomRegistry.set(hotShellSnapshotAtom, snapshot);
  writeHotShellSnapshotSync(snapshot);
}

const GOAT2_SHELL_CURSOR_KEY_PREFIX = "goat2:shell-cursor:";
const EMPTY_HOT_SHELL_ENVIRONMENTS: ReadonlyArray<EnvironmentConnectionSummary> = Object.freeze([]);
const EMPTY_HOT_SHELL_THREAD_SHELLS: ReadonlyArray<EnvironmentThreadShell> = Object.freeze([]);
const HOT_SHELL_PLACEHOLDER_PROVIDER = ProviderInstanceId.make("cached");
const HOT_SHELL_PLACEHOLDER_MODEL = "cached";

export interface PersistedShellWireCursor {
  readonly epoch: string;
  readonly cardSeq: number;
  readonly remotes?: ReadonlyArray<{
    readonly nodeId: string;
    readonly epoch: string;
    readonly cardSeq: number;
  }>;
}

export interface SeededShellCursor {
  readonly environmentId: EnvironmentId;
  readonly cursor: string | null;
  readonly persistedWireCursor: PersistedShellWireCursor | null;
}

/**
 * Projects a compact L1 hot-shell machine entry into a lightweight WorkspaceEnvironment
 * for Frame-0 machine pills/lists before the live connection catalog finishes hydrating.
 */
export function mapHotShellMachineToWorkspaceEnvironment(
  machine: CompactMachineSummary,
): EnvironmentConnectionSummary {
  const connectionState: EnvironmentConnectionPhase =
    machine.status === "offline"
      ? "offline"
      : machine.status === "error"
        ? "error"
        : machine.status === "online"
          ? "connecting"
          : "available";
  return {
    environmentId: EnvironmentId.make(machine.id),
    environmentLabel: machine.name,
    displayUrl: "",
    isRelayManaged: machine.route === "relayed",
    isEnabled: true,
    connectionState,
    connectionError: null,
    connectionErrorTraceId: null,
  };
}

/**
 * Synthesizes a valid EnvironmentThreadShell row from a compact L1 hot-shell card
 * so Home and Bots lists paint cached rows immediately on Frame 0.
 */
export function mapHotShellCardToThreadShell(card: HotShellCardSummary): EnvironmentThreadShell {
  const environmentId = EnvironmentId.make(card.environmentId);
  const threadId = ThreadId.make(card.threadId);
  const projectId = ProjectId.make(card.projectId);
  const updatedAt = DateTime.makeUnsafe(
    Number.isFinite(card.updatedAtMs) && card.updatedAtMs > 0 ? card.updatedAtMs : 0,
  );
  const status =
    card.status === "waiting" ? "waiting" : card.status === "active" ? "running" : "idle";
  const latestVisibleMessage =
    card.preview !== undefined && card.preview.length > 0
      ? {
          id: MessageId.make(`hot-shell:${card.threadId}`),
          role: "assistant" as const,
          text: card.preview,
          updatedAt,
        }
      : null;

  const wireShell: OrchestrationV2ThreadShell = {
    id: threadId,
    projectId,
    title: card.title,
    providerInstanceId: HOT_SHELL_PLACEHOLDER_PROVIDER,
    modelSelection: {
      instanceId: HOT_SHELL_PLACEHOLDER_PROVIDER,
      model: HOT_SHELL_PLACEHOLDER_MODEL,
    },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    activeProviderThreadId: null,
    lineage: {
      rootThreadId: threadId,
      parentThreadId: null,
      relationshipToParent: null,
    },
    forkedFrom: null,
    createdBy: "user",
    creationSource: "mobile",
    latestRunId: null,
    activeRunId: null,
    status,
    activityRunStatus: status === "idle" ? null : status,
    pendingRuntimeRequest: null,
    latestVisibleMessage,
    latestUserMessageAt: updatedAt,
    hasActionableProposedPlan: false,
    itemCount: 0,
    visibleItemCount: 0,
    createdAt: updatedAt,
    updatedAt,
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    pinnedAt: card.status === "pinned" ? updatedAt : null,
    lastVisitedAt: null,
    deletedAt: null,
  };

  return presentThreadShell(environmentId, wireShell);
}

/** Frame-0 cached workspace environments hydrated synchronously from `hotShellSnapshotAtom`. */
export const hotShellEnvironmentsAtom = Atom.make(
  (get): ReadonlyArray<EnvironmentConnectionSummary> => {
    const snapshot = get(hotShellSnapshotAtom);
    if (snapshot === null || snapshot.machines.length === 0) {
      return EMPTY_HOT_SHELL_ENVIRONMENTS;
    }
    return snapshot.machines.map(mapHotShellMachineToWorkspaceEnvironment);
  },
).pipe(Atom.withLabel("mobile-hot-shell-environments"));

/** Frame-0 cached thread rows hydrated synchronously from `hotShellSnapshotAtom.cards` (newest first). */
export const hotShellThreadShellsAtom = Atom.make(
  (get): ReadonlyArray<EnvironmentThreadShell> => {
    const snapshot = get(hotShellSnapshotAtom);
    if (snapshot === null || snapshot.cards.length === 0) {
      return EMPTY_HOT_SHELL_THREAD_SHELLS;
    }
    return [...snapshot.cards]
      .sort((left, right) => right.updatedAtMs - left.updatedAtMs)
      .map(mapHotShellCardToThreadShell);
  },
).pipe(Atom.withLabel("mobile-hot-shell-thread-shells"));

/** Reads the cached shell cursor string for an environment from `hotShellSnapshotAtom` (0 awaits). */
export function hotShellCursorForEnvironment(
  environmentId: EnvironmentId,
  registry: Pick<AtomRegistry.AtomRegistry, "get"> = appAtomRegistry,
): string | null {
  const snapshot = registry.get(hotShellSnapshotAtom) ?? readHotShellSnapshotSync();
  const cursor = snapshot?.cursors[environmentId];
  return typeof cursor === "string" && cursor.length > 0 ? cursor : null;
}

/** Reads the persisted structured wire shell cursor for an environment from synchronous KV storage. */
export function readPersistedShellWireCursorSync(
  environmentId: EnvironmentId,
  kv: HotShellKvStore = defaultCoalescedCursorKvStore,
): PersistedShellWireCursor | null {
  try {
    const raw = kv.getStringSync(`${GOAT2_SHELL_CURSOR_KEY_PREFIX}${environmentId}`);
    if (raw === null || raw.trim() === "") return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const record = parsed as Record<string, unknown>;
    if (
      typeof record.epoch !== "string" ||
      typeof record.cardSeq !== "number" ||
      !Number.isFinite(record.cardSeq)
    ) {
      return null;
    }
    if (record.remotes !== undefined) {
      if (!Array.isArray(record.remotes)) return null;
      const remotes: Array<{
        readonly nodeId: string;
        readonly epoch: string;
        readonly cardSeq: number;
      }> = [];
      for (const item of record.remotes) {
        if (
          typeof item !== "object" ||
          item === null ||
          Array.isArray(item) ||
          typeof (item as Record<string, unknown>).nodeId !== "string" ||
          typeof (item as Record<string, unknown>).epoch !== "string" ||
          typeof (item as Record<string, unknown>).cardSeq !== "number" ||
          !Number.isFinite((item as Record<string, unknown>).cardSeq)
        ) {
          return null;
        }
        remotes.push({
          nodeId: (item as Record<string, unknown>).nodeId as string,
          epoch: (item as Record<string, unknown>).epoch as string,
          cardSeq: (item as Record<string, unknown>).cardSeq as number,
        });
      }
      return { epoch: record.epoch, cardSeq: record.cardSeq, remotes };
    }
    return { epoch: record.epoch, cardSeq: record.cardSeq };
  } catch {
    return null;
  }
}

/**
 * Seeds the known initial shell cursor for an environment from synchronous L1 hot-shell
 * state and persisted wire cursor KV storage (0 awaits).
 */
export function seedShellCursorFromHotShell(
  environmentId: EnvironmentId,
  options?: {
    readonly registry?: Pick<AtomRegistry.AtomRegistry, "get">;
    readonly kv?: HotShellKvStore;
  },
): SeededShellCursor {
  const registry = options?.registry ?? appAtomRegistry;
  const kv = options?.kv ?? defaultCoalescedCursorKvStore;
  const persistedWireCursor = readPersistedShellWireCursorSync(environmentId, kv);
  const hotShellCursor = hotShellCursorForEnvironment(environmentId, registry);
  return {
    environmentId,
    cursor:
      hotShellCursor ??
      (persistedWireCursor !== null ? String(persistedWireCursor.cardSeq) : null),
    persistedWireCursor,
  };
}

function mapConnectionPhaseToMachineStatus(
  connection: SupervisorConnectionState,
  shellState: EnvironmentShellState,
): CompactMachineStatus {
  if (connection === AVAILABLE_CONNECTION_STATE) {
    return shellState.status === "live"
      ? "online"
      : shellState.status === "cached"
        ? "idle"
        : "sleeping";
  }
  switch (presentConnectionState(connection).phase) {
    case "connected":
      return "online";
    case "connecting":
    case "reconnecting":
      return "idle";
    case "error":
    case "unsupported":
      return "error";
    case "offline":
      return "offline";
    case "available":
      return "sleeping";
  }
}

function mapTargetToRouteKind(entry: ConnectionCatalogEntry): CompactRouteKind {
  switch (entry.target._tag) {
    case "RelayConnectionTarget":
      return "relayed";
    case "HubProxyConnectionTarget":
      return "via-home";
    case "Goat2PenConnectionTarget":
    case "PrimaryConnectionTarget":
    case "BearerConnectionTarget":
    case "SshConnectionTarget":
      return "direct";
    default:
      return "none";
  }
}

/**
 * Which machines the cold-start snapshot keeps when there are more than HOT_SHELL_MAX_MACHINES
 * (docs/lanes/goat2_fleet_scale_100.md M2: it used to keep the first 30 by catalog order, so at 100 machines a machine
 * with running or waiting threads could be absent at cold start). Order: the focused machine, live ones, machines whose
 * last summary had waiting or running threads, then by last activity (newest first), then catalog order.
 */
export function hotShellMachineOrder<Id extends string>(
  enabledIds: ReadonlyArray<Id>,
  input: {
    readonly activeId: string | null;
    readonly liveIds: ReadonlySet<string>;
    readonly previous: ReadonlyMap<string, Pick<CompactMachineSummary, "waiting" | "running" | "lastActivityMs">>;
  },
): Array<Id> {
  const rank = (id: string) => {
    if (id === input.activeId) return 0;
    if (input.liveIds.has(id)) return 1;
    const prev = input.previous.get(id);
    if (prev !== undefined && prev.waiting + prev.running > 0) return 2;
    return 3;
  };
  return enabledIds
    .map((id, index) => ({ id, index, rank: rank(id), at: input.previous.get(id)?.lastActivityMs ?? 0 }))
    .sort((a, b) => a.rank - b.rank || b.at - a.at || a.index - b.index)
    .map((entry) => entry.id);
}

export function buildHotShellSnapshotFromRegistry(
  registry: Pick<AtomRegistry.AtomRegistry, "get"> = appAtomRegistry,
  options?: { readonly now?: () => number },
): HotShellSnapshot {
  const catalog = registry.get(environmentCatalog.catalogValueAtom);
  const previous = registry.get(hotShellSnapshotAtom) ?? readHotShellSnapshotSync();
  const activeMachineId = registry.get(focusedMachineIdAtom);
  const liveIdSet = new Set(registry.get(liveMachineIdsAtom));

  const previousMachineById = new Map<string, CompactMachineSummary>();
  for (const machine of previous?.machines ?? []) {
    previousMachineById.set(machine.id, machine);
  }
  const enabledIds = hotShellMachineOrder([...enabledEnvironmentIds(catalog)], {
    activeId: activeMachineId,
    liveIds: liveIdSet,
    previous: previousMachineById,
  }).slice(0, HOT_SHELL_MAX_MACHINES);
  const previousCardsByEnv = new Map<string, Array<HotShellCardSummary>>();
  for (const card of previous?.cards ?? []) {
    const existing = previousCardsByEnv.get(card.environmentId);
    if (existing) {
      existing.push(card);
    } else {
      previousCardsByEnv.set(card.environmentId, [card]);
    }
  }

  const machines: Array<CompactMachineSummary> = [];
  const cards: Array<HotShellCardSummary> = [];
  const cursors: Record<string, string> = {};
  let totalNeedsYou = 0;
  let totalUnread = 0;
  let totalPendingApprovals = 0;
  let hasAnyLoadedSnapshot = false;

  for (const environmentId of enabledIds) {
    if (resumeCacheBlocked(environmentId)) continue;
    const entry = catalog.entries.get(environmentId);
    if (entry === undefined) continue;
    const isLive = liveIdSet.has(environmentId);
    let shellState: EnvironmentShellState | null = null;
    let connection: SupervisorConnectionState | null = null;
    if (isLive) {
      shellState = registry.get(environmentShell.stateValueAtom(environmentId));
      if (Option.isSome(shellState.snapshot) && retiredSnapshots.has(shellState.snapshot.value)) continue;
      connection = AsyncResult.getOrElse(
        registry.get(environmentCatalog.stateAtom(environmentId)),
        () => AVAILABLE_CONNECTION_STATE,
      );
    }

    let waiting = 0;
    let running = 0;
    let unread = 0;
    let lastActivityMs = 0;
    let summarySeq = 0;
    let machineStatus: CompactMachineStatus;

    if (shellState !== null && Option.isSome(shellState.snapshot)) {
      hasAnyLoadedSnapshot = true;
      const snapshot = shellState.snapshot.value;
      summarySeq = snapshot.snapshotSequence;
      cursors[environmentId] = String(snapshot.snapshotSequence);

      for (const thread of snapshot.threads) {
        if (thread.archivedAt !== null || thread.deletedAt !== null) continue;
        const updatedAtMs = DateTime.toEpochMillis(thread.updatedAt);
        if (updatedAtMs > lastActivityMs) {
          lastActivityMs = updatedAtMs;
        }
        const isWaiting =
          thread.pendingRuntimeRequest !== null ||
          thread.hasActionableProposedPlan ||
          thread.activityRunStatus === "waiting";
        const isRunning =
          thread.activeRunId !== null ||
          thread.status === "running" ||
          thread.activityRunStatus === "running" ||
          thread.activityRunStatus === "starting" ||
          thread.activityRunStatus === "preparing";
        const isUnread =
          thread.settledOverride !== "settled" &&
          (thread.lastVisitedAt === null ||
            thread.lastVisitedAt === undefined ||
            updatedAtMs > DateTime.toEpochMillis(thread.lastVisitedAt));
        const isPinned = thread.pinnedAt !== null && thread.pinnedAt !== undefined;

        if (isWaiting) {
          waiting += 1;
          totalNeedsYou += 1;
        }
        if (thread.pendingRuntimeRequest !== null) {
          totalPendingApprovals += 1;
        }
        if (isRunning) {
          running += 1;
        }
        if (isUnread) {
          unread += 1;
          totalUnread += 1;
        }

        const preview = thread.latestVisibleMessage?.text;
        cards.push({
          environmentId: String(environmentId),
          threadId: String(thread.id),
          projectId: String(thread.projectId),
          title: thread.title,
          status: isPinned ? "pinned" : isWaiting ? "waiting" : isRunning ? "active" : "idle",
          updatedAtMs,
          ...(preview !== undefined && preview.length > 0 ? { preview } : {}),
        });
      }
      machineStatus = mapConnectionPhaseToMachineStatus(
        connection ?? AVAILABLE_CONNECTION_STATE,
        shellState,
      );
    } else {
      const envKey = String(environmentId);
      const prevMachine = previousMachineById.get(envKey);
      if (prevMachine !== undefined) {
        waiting = prevMachine.waiting;
        running = prevMachine.running;
        unread = prevMachine.unread;
        lastActivityMs = prevMachine.lastActivityMs;
        summarySeq = prevMachine.summarySeq;
        totalNeedsYou += prevMachine.waiting;
        totalUnread += prevMachine.unread;
      }
      const prevCards = previousCardsByEnv.get(envKey);
      if (prevCards !== undefined) {
        for (const card of prevCards) {
          cards.push(card);
        }
      }
      const previousCursor = previous?.cursors[environmentId];
      const fallbackCursor =
        previousCursor !== undefined && previousCursor.length > 0
          ? previousCursor
          : (() => {
              const persistedCursor = readPersistedShellWireCursorSync(environmentId);
              return persistedCursor !== null ? String(persistedCursor.cardSeq) : undefined;
            })();
      if (fallbackCursor !== undefined && fallbackCursor.length > 0) {
        cursors[environmentId] = fallbackCursor;
        const parsedSeq = Number(fallbackCursor);
        if (Number.isFinite(parsedSeq) && parsedSeq >= 0) {
          summarySeq = Math.floor(parsedSeq);
        }
      }
      machineStatus =
        isLive && shellState !== null
          ? mapConnectionPhaseToMachineStatus(
              connection ?? AVAILABLE_CONNECTION_STATE,
              shellState,
            )
          : (prevMachine?.status ?? "sleeping");
    }

    machines.push({
      id: String(environmentId),
      name: entry.target.label,
      status: machineStatus,
      route: mapTargetToRouteKind(entry),
      waiting,
      running,
      unread,
      lastActivityMs,
      summarySeq,
    });
  }

  const draftsLoaded = registry.get(composerDraftsLoadedAtom);
  const liveDrafts = registry.get(composerDraftsAtom);
  const composerDrafts: Record<string, string> = draftsLoaded
    ? {}
    : { ...previous?.composerDrafts };
  for (const [draftKey, draft] of Object.entries(liveDrafts)) {
    if (draft.text.length > 0) {
      composerDrafts[draftKey] = draft.text;
    } else if (draftsLoaded) {
      delete composerDrafts[draftKey];
    }
  }

  const queuedByThread = registry.get(threadOutboxManager.queuedMessagesByThreadKeyAtom);
  let outboxCount = 0;
  for (const queue of Object.values(queuedByThread)) {
    outboxCount += queue.length;
  }

  return {
    schemaVersion: HOT_SHELL_SCHEMA_VERSION,
    savedAt: (options?.now ?? Date.now)(),
    lastRoute: previous?.lastRoute ?? null,
    activeMachineId: activeMachineId === null ? null : String(activeMachineId),
    machines,
    cards,
    pinnedBots: previous?.pinnedBots ?? [],
    inboxCounts: {
      needsYou: totalNeedsYou,
      unread: totalUnread,
      pendingApprovals: hasAnyLoadedSnapshot
        ? totalPendingApprovals
        : (previous?.inboxCounts.pendingApprovals ?? totalPendingApprovals),
    },
    cursors,
    composerDrafts,
    outboxCount,
  };
}

/**
 * Compacts and writes the current L1 hot-shell snapshot synchronously (<= 256 KiB, <= 30
 * machines, <= 50 prioritized cards) and refreshes `hotShellSnapshotAtom`.
 */
export function persistHotShellSnapshot(
  registry: Pick<AtomRegistry.AtomRegistry, "get" | "set"> = appAtomRegistry,
  options?: { readonly now?: () => number },
): HotShellWriteResult | null {
  try {
    const snapshot = buildHotShellSnapshotFromRegistry(registry, options);
    const result = writeHotShellSnapshotSync(snapshot);
    registry.set(hotShellSnapshotAtom, result.snapshot);
    return result;
  } catch {
    return null;
  }
}

export { sameHotShellSnapshotContent };

/**
 * Compacts and writes the current L1 hot-shell snapshot asynchronously via SQLite `runAsync`
 * so live typing and WebSocket updates never block the JS thread on synchronous disk I/O.
 */
export function persistHotShellSnapshotAsync(
  registry: Pick<AtomRegistry.AtomRegistry, "get" | "set"> = appAtomRegistry,
  options?: { readonly now?: () => number },
): Promise<HotShellWriteResult | null> {
  try {
    const snapshot = buildHotShellSnapshotFromRegistry(registry, options);
    const pending = writeHotShellSnapshotAsync(snapshot);
    const cached = readHotShellSnapshotSync();
    if (cached !== null && !sameHotShellSnapshotContent(registry.get(hotShellSnapshotAtom), cached)) {
      registry.set(hotShellSnapshotAtom, cached);
    }
    return pending.catch(() => null);
  } catch {
    return Promise.resolve(null);
  }
}

/**
 * Active live machine window capped at MAX_LIVE_MACHINES (1 focused + <= 2 pinned/recent).
 */
export const liveMachineIdsAtom = Atom.make((get): ReadonlyArray<EnvironmentId> => {
  const catalog = get(environmentCatalog.catalogValueAtom);
  if (!catalog.isReady) return [];
  return selectLiveEnvironmentIds({
    enabledIds: [...enabledEnvironmentIds(catalog)],
    focusedId: get(focusedMachineIdAtom),
    pinnedIds: get(pinnedMachineIdsAtom),
    recentIds: get(recentMachineIdsAtom),
    maxLiveMachines: MAX_LIVE_MACHINES,
  });
}).pipe(Atom.withLabel("mobile-live-machine-ids"));

function fnv1aHash32(text: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return (hash >>> 0).toString(36);
}

function hotShellThreadIsRunning(thread: OrchestrationV2ShellSnapshot["threads"][number]): boolean {
  return (
    thread.activeRunId !== null ||
    thread.status === "running" ||
    thread.activityRunStatus === "running" ||
    thread.activityRunStatus === "starting" ||
    thread.activityRunStatus === "preparing"
  );
}

function hotShellThreadTriggerPart(thread: OrchestrationV2ShellSnapshot["threads"][number]): string {
  const isRunning = hotShellThreadIsRunning(thread);
  const isWaiting =
    thread.pendingRuntimeRequest !== null ||
    thread.hasActionableProposedPlan ||
    thread.activityRunStatus === "waiting";
  // Ignore streaming-only fields (`updatedAt`, `itemCount`, `visibleItemCount`,
  // `latestVisibleMessage`, `snapshotSequence`) while a thread is actively running so active
  // runs never trigger synchronous SQLite writes on the JS thread during streaming.
  const idleStamp = isRunning ? "" : String(DateTime.toEpochMillis(thread.updatedAt));
  return `${thread.id}:${thread.title}:${isRunning ? 1 : 0}:${isWaiting ? 1 : 0}:${thread.pinnedAt ? 1 : 0}:${thread.settledOverride ?? ""}:${thread.lastVisitedAt ? DateTime.toEpochMillis(thread.lastVisitedAt) : ""}:${idleStamp}`;
}

const hotShellPersistenceTriggerAtom = Atom.make((get): string => {
  const catalog = get(environmentCatalog.catalogValueAtom);
  const storedHub = get(storedHubIdAtom);
  const focused = get(focusedMachineIdAtom);
  const liveIds = get(liveMachineIdsAtom);
  const drafts = get(composerDraftsAtom);
  const outbox = get(threadOutboxManager.queuedMessagesByThreadKeyAtom);
  const parts: string[] = [
    `ready=${catalog.isReady ? 1 : 0}`,
    `hub=${storedHub ?? ""}`,
    `focus=${focused ?? ""}`,
    `live=${liveIds.join(",")}`,
  ];
  for (const [envId, entry] of catalog.entries) {
    parts.push(`c:${envId}:${entry.enabled ? 1 : 0}:${entry.target.label}`);
  }
  for (const [key, draft] of Object.entries(drafts)) {
    if (draft.text.length > 0) parts.push(`d:${key}=${draft.text.length}:${fnv1aHash32(draft.text)}`);
  }
  for (const [key, queue] of Object.entries(outbox)) {
    if (queue.length > 0) parts.push(`o:${key}=${queue.length}`);
  }
  for (const environmentId of liveIds) {
    const shell = get(environmentShell.stateValueAtom(environmentId));
    const conn = AsyncResult.getOrElse(
      get(environmentCatalog.stateAtom(environmentId)),
      () => AVAILABLE_CONNECTION_STATE,
    );
    const phase = mapConnectionPhaseToMachineStatus(conn, shell);
    const snapshot = Option.getOrNull(shell.snapshot);
    const threadParts: string[] = [];
    if (snapshot !== null) {
      for (const thread of snapshot.threads) {
        if (thread.archivedAt !== null || thread.deletedAt !== null) continue;
        threadParts.push(hotShellThreadTriggerPart(thread));
      }
    }
    parts.push(`s:${environmentId}:${shell.status}:${phase}:${threadParts.join(",")}`);
  }
  return parts.join("|");
}).pipe(Atom.withLabel("mobile-hot-shell-persistence-trigger"));

const hotShellHasRunningThreadAtom = Atom.make((get): boolean => {
  for (const environmentId of get(liveMachineIdsAtom)) {
    const snapshot = Option.getOrNull(get(environmentShell.stateValueAtom(environmentId)).snapshot);
    if (snapshot?.threads.some((thread) => thread.archivedAt === null && thread.deletedAt === null && hotShellThreadIsRunning(thread))) return true;
  }
  return false;
});

/**
 * Subscribes to shell/catalog/focus/draft updates and writes throttled L1 hot-shell snapshots
 * so cold launches always hydrate Frame 0 synchronously from fresh data.
 */
export function installHotShellPersistence(
  registry: AtomRegistry.AtomRegistry = appAtomRegistry,
  options?: { readonly throttleMs?: number; readonly now?: () => number },
): () => void {
  const now = options?.now ?? Date.now;
  let lastWriteAtMs = 0;
  let pendingTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  const flushSync = () => {
    if (disposed) return;
    pendingTimer = null;
    lastWriteAtMs = now();
    persistHotShellSnapshot(registry, { now });
  };

  const flushAsync = () => {
    if (disposed) return;
    pendingTimer = null;
    lastWriteAtMs = now();
    void persistHotShellSnapshotAsync(registry, { now });
  };

  const scheduleWrite = () => {
    if (disposed) return;
    if (!registry.get(environmentCatalog.catalogValueAtom).isReady) return;
    const throttleMs = Math.max(0, Math.floor(options?.throttleMs ?? (registry.get(hotShellHasRunningThreadAtom)
      ? HOT_SHELL_STREAMING_PERSIST_THROTTLE_MS : HOT_SHELL_PERSIST_THROTTLE_MS)));
    const elapsed = now() - lastWriteAtMs;
    const baseDelayMs = lastWriteAtMs === 0 || elapsed >= throttleMs ? 0 : Math.max(0, throttleMs - elapsed);
    // During the immediate post-background wake window, keep `pendingTimer` armed past settle
    // (so background flush never drops a write) without running snapshot compaction on Frame 0.
    const delayMs =
      options?.throttleMs === undefined && foregroundResumeCoordinator.isForegroundResumeSettling()
        ? Math.max(baseDelayMs, HOT_SHELL_RESUME_SETTLE_DELAY_MS)
        : baseDelayMs;
    // Always yield off the current keystroke / WS message stack and persist asynchronously.
    if (pendingTimer === null) {
      pendingTimer = setTimeout(flushAsync, delayMs);
    }
  };

  let lastHomeKey: string | null = null;
  const syncHomeEnvironment = () => {
    const catalog = registry.get(environmentCatalog.catalogValueAtom);
    if (!catalog.isReady) return;
    const enabled = [...enabledEnvironmentIds(catalog)];
    const storedHub = registry.get(storedHubIdAtom) ?? readStoredHubEnvironmentIdSync();
    const resolvedHub =
      storedHub !== null && enabled.includes(storedHub) ? storedHub : (enabled[0] ?? null);
    const target = resolvedHub !== null ? catalog.entries.get(resolvedHub)?.target : undefined;
    const nodeId =
      target !== undefined && "nodeId" in target && typeof target.nodeId === "string"
        ? target.nodeId
        : null;
    const key = `${resolvedHub ?? ""}:${nodeId ?? ""}`;
    if (key === lastHomeKey) return;
    lastHomeKey = key;
    ConnectionRuntime.setMobileHomeEnvironment(resolvedHub, nodeId);
  };

  let lastVisibleKey: string | null = null;
  const syncVisibleMachines = () => {
    const catalog = registry.get(environmentCatalog.catalogValueAtom);
    if (!catalog.isReady) return;
    const liveIds = registry.get(liveMachineIdsAtom);
    const visible: Array<GovernedMachineRef> = [];
    for (const environmentId of liveIds) {
      const entry = catalog.entries.get(environmentId);
      if (entry === undefined) continue;
      const target = entry.target;
      const nodeId =
        "nodeId" in target && typeof target.nodeId === "string"
          ? target.nodeId
          : String(environmentId);
      visible.push({
        nodeId,
        name: target.label || String(environmentId),
      });
    }
    const key = visible.map((machine) => `${machine.nodeId}:${machine.name}`).join("|");
    if (key === lastVisibleKey) return;
    lastVisibleKey = key;
    if (typeof ConnectionRuntime.setVisibleMobileMachines === "function") {
      ConnectionRuntime.setVisibleMobileMachines(visible);
    }
  };

  syncHomeEnvironment();
  syncVisibleMachines();

  const unsubscribe = registry.subscribe(hotShellPersistenceTriggerAtom, () => {
    syncHomeEnvironment();
    syncVisibleMachines();
    scheduleWrite();
  });
  const unregisterBackgroundFlush = registerAppBackgroundFlushHook(() => {
    if (disposed || !registry.get(environmentCatalog.catalogValueAtom).isReady) return;
    if (pendingTimer !== null) {
      clearTimeout(pendingTimer);
      pendingTimer = null;
      flushSync();
    }
  });

  return () => {
    disposed = true;
    if (pendingTimer !== null) {
      clearTimeout(pendingTimer);
      pendingTimer = null;
    }
    unregisterBackgroundFlush();
    unsubscribe();
  };
}

/**
 * Shell summary strictly scoped to the live primary machines (Socket #1 Hub + focused/pinned,
 * capped at MAX_LIVE_MACHINES), never fanning out across 30 sleeping machines. Falls back to
 * synchronous L1 `hotShellSnapshotAtom` on Frame 0 so cached launches avoid blocking skeletons.
 */
export const environmentShellSummaryAtom = Atom.make((get): EnvironmentShellSummary => {
  const liveIds = get(liveMachineIdsAtom);
  let hasSnapshot = false;
  let hasSynchronizingShell = false;
  let hasCachedShell = false;
  let hasLiveShell = false;
  let firstError: string | null = null;

  for (const environmentId of liveIds) {
    const state = get(environmentShell.stateValueAtom(environmentId));
    if (Option.isSome(state.snapshot)) hasSnapshot = true;
    if (state.status === "synchronizing") hasSynchronizingShell = true;
    if (state.status === "cached") hasCachedShell = true;
    if (state.status === "live") hasLiveShell = true;
    if (firstError === null && Option.isSome(state.error)) {
      firstError = state.error.value;
    }
  }

  if (!hasSnapshot) {
    const hotShell = get(hotShellSnapshotAtom);
    if (hotShell !== null && hotShell.cards.length > 0) {
      hasSnapshot = true;
      hasCachedShell = true;
    }
  }

  return {
    hasSnapshot,
    hasSynchronizingShell,
    hasCachedShell,
    hasLiveShell,
    firstError,
  };
}).pipe(Atom.withLabel("mobile-scoped-shell-summary"));

const EMPTY_ENVIRONMENT_SHELL_STATE_ATOM = Atom.make<EnvironmentShellState>(EMPTY_SHELL_STATE);

const shellStatus = (state: EnvironmentShellState) => state.status;
const shellHasError = (state: EnvironmentShellState) => Option.isSome(state.error);
// The empty placeholder stands until the environment has read its cached shell.
const shellCacheRead = (state: EnvironmentShellState) => state !== EMPTY_SHELL_STATE;

export function useEnvironmentShellReadiness(environmentId: EnvironmentId | null) {
  const atom =
    environmentId === null
      ? EMPTY_ENVIRONMENT_SHELL_STATE_ATOM
      : environmentShell.stateValueAtom(environmentId);
  return {
    status: useAtomValue(atom, shellStatus),
    hasError: useAtomValue(atom, shellHasError),
    cacheRead: useAtomValue(atom, shellCacheRead),
  };
}
