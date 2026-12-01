import {
  AVAILABLE_CONNECTION_STATE,
  presentConnectionState,
  type ConnectionCatalogEntry,
  type SupervisorConnectionState,
} from "@goat/client-runtime/connection";
import { enabledEnvironmentIds } from "@goat/client-runtime/state/connections";
import {
  createEnvironmentShellAtoms,
  createEnvironmentSnapshotAtom,
  createShellEnvironmentAtoms,
  EMPTY_SHELL_STATE,
  type EnvironmentShellState,
  type EnvironmentShellSummary,
} from "@goat/client-runtime/state/shell";
import { useAtomValue } from "@effect/atom-react";
import type { EnvironmentId } from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity";

import { environmentCatalog } from "../connection/catalog";
import {
  connectionAtomRuntime,
  focusMobileMachine,
  setMobileHomeEnvironment,
} from "../connection/runtime";
import {
  HOT_SHELL_MAX_MACHINES,
  HOT_SHELL_SCHEMA_VERSION,
  readHotShellSnapshotSync,
  readStoredHubEnvironmentIdSync,
  writeHotShellSnapshotSync,
  type CompactMachineStatus,
  type CompactMachineSummary,
  type CompactRouteKind,
  type HotShellCardSummary,
  type HotShellSnapshot,
  type HotShellWriteResult,
} from "../persistence/hot-shell-store";
import { appAtomRegistry } from "./atom-registry";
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

export const HOT_SHELL_PERSIST_THROTTLE_MS = 500;

export const shellEnvironment = createShellEnvironmentAtoms(connectionAtomRuntime);
export const environmentShell = createEnvironmentShellAtoms(connectionAtomRuntime);
export const environmentSnapshotAtom = createEnvironmentSnapshotAtom(environmentShell.stateAtom);

registerMachineFocusHandler((environmentId) => {
  if (environmentId === null) {
    focusMobileMachine(null, null);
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
  focusMobileMachine({ nodeId, name }, environmentId);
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

export function buildHotShellSnapshotFromRegistry(
  registry: Pick<AtomRegistry.AtomRegistry, "get"> = appAtomRegistry,
  options?: { readonly now?: () => number },
): HotShellSnapshot {
  const catalog = registry.get(environmentCatalog.catalogValueAtom);
  const previous = registry.get(hotShellSnapshotAtom) ?? readHotShellSnapshotSync();
  const activeMachineId = registry.get(focusedMachineIdAtom);
  const enabledIds = [...enabledEnvironmentIds(catalog)].slice(0, HOT_SHELL_MAX_MACHINES);

  const machines: Array<CompactMachineSummary> = [];
  const cards: Array<HotShellCardSummary> = [];
  const cursors: Record<string, string> = {};
  let totalNeedsYou = 0;
  let totalUnread = 0;
  let totalPendingApprovals = 0;

  for (const environmentId of enabledIds) {
    const entry = catalog.entries.get(environmentId);
    if (entry === undefined) continue;
    const shellState = registry.get(environmentShell.stateValueAtom(environmentId));
    const connection = AsyncResult.getOrElse(
      registry.get(environmentCatalog.stateAtom(environmentId)),
      () => AVAILABLE_CONNECTION_STATE,
    );

    let waiting = 0;
    let running = 0;
    let unread = 0;
    let lastActivityMs = 0;
    let summarySeq = 0;

    if (Option.isSome(shellState.snapshot)) {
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
    }

    machines.push({
      id: String(environmentId),
      name: entry.target.label,
      status: mapConnectionPhaseToMachineStatus(connection, shellState),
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
      pendingApprovals: totalPendingApprovals,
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

const hotShellPersistenceTriggerAtom = Atom.make((get) => {
  const catalog = get(environmentCatalog.catalogValueAtom);
  const focused = get(focusedMachineIdAtom);
  const drafts = get(composerDraftsAtom);
  const outbox = get(threadOutboxManager.queuedMessagesByThreadKeyAtom);
  const enabledIds = [...enabledEnvironmentIds(catalog)].slice(0, HOT_SHELL_MAX_MACHINES);
  const shells = enabledIds.map((environmentId) => {
    const shell = get(environmentShell.stateValueAtom(environmentId));
    const conn = get(environmentCatalog.stateAtom(environmentId));
    return {
      environmentId,
      status: shell.status,
      snapshot: Option.getOrNull(shell.snapshot),
      conn,
    };
  });
  return { catalogIsReady: catalog.isReady, focused, drafts, outbox, shells };
}).pipe(Atom.withLabel("mobile-hot-shell-persistence-trigger"));

/**
 * Subscribes to shell/catalog/focus/draft updates and writes throttled L1 hot-shell snapshots
 * so cold launches always hydrate Frame 0 synchronously from fresh data.
 */
export function installHotShellPersistence(
  registry: AtomRegistry.AtomRegistry = appAtomRegistry,
  options?: { readonly throttleMs?: number; readonly now?: () => number },
): () => void {
  const throttleMs = Math.max(0, Math.floor(options?.throttleMs ?? HOT_SHELL_PERSIST_THROTTLE_MS));
  const now = options?.now ?? Date.now;
  let lastWriteAtMs = 0;
  let pendingTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  const flush = () => {
    if (disposed) return;
    pendingTimer = null;
    lastWriteAtMs = now();
    persistHotShellSnapshot(registry, { now });
  };

  const scheduleWrite = () => {
    if (disposed) return;
    if (!registry.get(environmentCatalog.catalogValueAtom).isReady) return;
    const elapsed = now() - lastWriteAtMs;
    if (lastWriteAtMs === 0 || elapsed >= throttleMs) {
      if (pendingTimer !== null) {
        clearTimeout(pendingTimer);
        pendingTimer = null;
      }
      flush();
      return;
    }
    if (pendingTimer === null) {
      pendingTimer = setTimeout(flush, Math.max(0, throttleMs - elapsed));
    }
  };

  let lastHomeKey: string | null = null;
  const syncHomeEnvironment = () => {
    const catalog = registry.get(environmentCatalog.catalogValueAtom);
    if (!catalog.isReady) return;
    const enabled = [...enabledEnvironmentIds(catalog)];
    const storedHub = readStoredHubEnvironmentIdSync();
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
    setMobileHomeEnvironment(resolvedHub, nodeId);
  };

  syncHomeEnvironment();

  const unsubscribe = registry.subscribe(hotShellPersistenceTriggerAtom, () => {
    syncHomeEnvironment();
    scheduleWrite();
  });

  return () => {
    disposed = true;
    if (pendingTimer !== null) {
      clearTimeout(pendingTimer);
      pendingTimer = null;
    }
    unsubscribe();
  };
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

/**
 * Shell summary strictly scoped to the live primary machines (Socket #1 Hub + focused/pinned,
 * capped at MAX_LIVE_MACHINES), never fanning out across 30 sleeping machines.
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
