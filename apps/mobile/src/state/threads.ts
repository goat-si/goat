import { clearDeletedThreadDraft } from "./clearDeletedThreadDraft";
import { EnvironmentSupervisor } from "@goat/client-runtime/connection";
import { createDecisionInboxAtoms } from "@goat/client-runtime/state/decision-inbox";
import { createChildThreadApprovalsAtom } from "@goat/client-runtime/state/thread-requests";
import {
  createEnvironmentCommand,
  createRuntimeCommand,
} from "@goat/client-runtime/state/runtime";
import { useAtomValue } from "@effect/atom-react";
import { parseThreadKey, threadKey } from "@goat/client-runtime/state/entities";
import {
  presentThreadShell,
  type EnvironmentThreadShell,
} from "@goat/client-runtime/state/models";
import {
  createEnvironmentThreadDetailAtoms,
  createEnvironmentThreadShellAtoms,
  createEnvironmentThreadStateAtoms,
  EMPTY_ENVIRONMENT_THREAD_STATE,
  type EnvironmentThreadState,
  type LoadEarlierThreadHistoryInput,
  type ThreadHistoryLoadEarlierResult,
  createOlderSettledThreadAtoms,
  createThreadEnvironmentAtoms,
  createThreadFamilyAtoms,
} from "@goat/client-runtime/state/threads";
import {
  EnvironmentId,
  MessageId,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
  type OrchestrationV2ThreadDetailSnapshot,
  type OrchestrationV2ThreadShell,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity";

import { environmentCatalog } from "../connection/catalog";
import {
  hydrateCachedThreadTailPage,
  type CachedThreadTailEntry,
  type CachedThreadTailPage,
} from "../connection/environment-cache-store";
import { connectionAtomRuntime } from "../connection/runtime";
import {
  defaultHotShellKvStore,
  type HotShellCardSummary,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";
import { channelEnvironment } from "./channels";
import {
  projectLaunchSubagentRows,
  type LaunchSubagentRow,
} from "../features/threads/threadListV2LaunchFold";
import { scopedThreadKey } from "../lib/scopedEntities";
import { mobileGoatBotHomeEnvironmentIdAtom } from "./goatBotHomeEnvironment";
import { environmentPresentations } from "./presentation";
import { serverEnvironment } from "./server";
import { appAtomRegistry } from "./atom-registry";
import {
  pendingThreadCreationOutcomesAtom,
  selectThreadCreationDetail,
} from "./pending-thread-creation";
import * as ShellState from "./shell";
import {
  createScopedSteadyShellAtoms,
  focusedMachineIdAtom,
  MAX_LIVE_MACHINES,
  pinnedMachineIdsAtom,
  recentMachineIdsAtom,
  recordMachineFocus,
} from "./steadyShells";
import { threadOutboxManager } from "./thread-outbox";

export const threadFamilies = createThreadFamilyAtoms(
  connectionAtomRuntime,
  ShellState.environmentShell.stateAtom,
);
export const olderSettledThreads = createOlderSettledThreadAtoms(
  connectionAtomRuntime,
  ShellState.environmentShell.stateAtom,
);
const baseThreadEnvironment = createThreadEnvironmentAtoms(
  connectionAtomRuntime,
  threadFamilies.snapshotAtom,
  ShellState.environmentShell.statusAtom,
);
const loadEarlierHistory = createEnvironmentCommand(connectionAtomRuntime, {
  label: baseThreadEnvironment.loadEarlierHistory.label,
  concurrency: {
    mode: "serial",
    key: ({
      environmentId,
      input,
    }: {
      readonly environmentId: EnvironmentId;
      readonly input: LoadEarlierThreadHistoryInput;
    }) => `history:${JSON.stringify([environmentId, input.threadId])}`,
  },
  execute: Effect.fn("MobileThreads.loadEarlierHistory")(function* (
    input: LoadEarlierThreadHistoryInput,
    registry,
    environmentId,
  ) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    if (supervisor.target._tag === "Goat2PenConnectionTarget") {
      const session = yield* SubscriptionRef.get(supervisor.session);
      if (Option.isNone(session)) {
        return {
          _tag: "error",
          message: "Environment is not connected.",
        } satisfies ThreadHistoryLoadEarlierResult;
      }
      const loadMethod = (
        session.value.client as unknown as Record<
          string,
          ((payload: unknown) => Effect.Effect<ThreadHistoryLoadEarlierResult, unknown>) | undefined
        >
      )["goat2.loadEarlierThreadHistory"];
      if (typeof loadMethod !== "function") {
        return {
          _tag: "error",
          message: "Earlier history loading is unavailable on this connection.",
        } satisfies ThreadHistoryLoadEarlierResult;
      }
      return yield* loadMethod({
        threadId: input.threadId,
        ...(input.throughEntryId !== undefined ? { throughEntryId: input.throughEntryId } : {}),
      }).pipe(
        Effect.catch((error) =>
          Effect.succeed({
            _tag: "error",
            message: error instanceof Error ? error.message : String(error),
          } satisfies ThreadHistoryLoadEarlierResult),
        ),
      );
    }
    const result = yield* Effect.promise(() =>
      baseThreadEnvironment.loadEarlierHistory.run(registry, { environmentId, input }),
    );
    if (result._tag === "Success") {
      return result.value;
    }
    return yield* Effect.failCause(result.cause);
  }),
});
export const threadEnvironment = {
  ...baseThreadEnvironment,
  loadEarlierHistory,
};
export const environmentThreads = createEnvironmentThreadStateAtoms(
  connectionAtomRuntime,
  (environmentId, threadId) => clearDeletedThreadDraft(scopedThreadKey(environmentId, threadId)),
);

const EMPTY_THREAD_STATE_RESULT = AsyncResult.success(EMPTY_ENVIRONMENT_THREAD_STATE);
// A thread whose creation is still queued or failed loads as not found, and that miss parks
// its stream as deleted, so every detail read waits until creation is delivered.
const awaitingCreationFamily = Atom.family((key: string) => {
  const ref = parseThreadKey(key);
  const outboxKey = scopedThreadKey(ref.environmentId, ref.threadId);
  return Atom.make(
    (get) =>
      selectThreadCreationDetail({
        threadRef: ref,
        threadKey: outboxKey,
        queuedMessagesByThreadKey: get(threadOutboxManager.queuedMessagesByThreadKeyAtom),
        outcomes: get(pendingThreadCreationOutcomesAtom),
      }).detailRef === null,
  ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`mobile-thread-awaiting-creation:${key}`));
});
const createdThreadStateFamily = Atom.family((key: string) => {
  const ref = parseThreadKey(key);
  return Atom.make((get) =>
    get(awaitingCreationFamily(key))
      ? EMPTY_THREAD_STATE_RESULT
      : get(environmentThreads.stateAtom(ref.environmentId, ref.threadId)),
  ).pipe(Atom.setIdleTTL(0), Atom.withLabel(`mobile-created-thread-state:${key}`));
});
function createdThreadStateAtom(environmentId: EnvironmentId, threadId: ThreadId) {
  return createdThreadStateFamily(threadKey({ environmentId, threadId }));
}

export const environmentThreadDetails = createEnvironmentThreadDetailAtoms(createdThreadStateAtom);
export const environmentThreadShells = createEnvironmentThreadShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  snapshotAtom: threadEnvironment.snapshotAtom,
  goatBotListedWork: channelEnvironment.listedBotWork,
  goatBotHomeWork: channelEnvironment.homeCurrentOpenableWorkByEnvironment,
  goatBotHomeEnvironmentId: mobileGoatBotHomeEnvironmentIdAtom,
});
const steadyShells = createScopedSteadyShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  focusedIdAtom: focusedMachineIdAtom,
  pinnedIdsAtom: pinnedMachineIdsAtom,
  recentIdsAtom: recentMachineIdsAtom,
  snapshotAtom: threadEnvironment.snapshotAtom,
  shellStateAtom: ShellState.environmentShell.stateValueAtom,
  rowActionsAtom: threadEnvironment.rowActionsAtom,
  connectionStateAtom: environmentCatalog.stateAtom,
  maxLiveMachines: MAX_LIVE_MACHINES,
});
/**
 * Live connection/focus window capped at MAX_LIVE_MACHINES = 3 (1 focused + <= 2 pinned/recent).
 * Used strictly for live connection/focus scoping rather than truncating displayed threads.
 */
export const steadyLiveMachineIdsAtom = steadyShells.liveMachineIdsAtom;
export const steadyShellsHoldingAtom = steadyShells.holdingAtom;

const FALLBACK_HOT_SHELL_PROVIDER = ProviderInstanceId.make("cached");
const FALLBACK_HOT_SHELL_MODEL = "cached";

function synthesizeHotShellCardFallback(card: HotShellCardSummary): EnvironmentThreadShell {
  if (
    Object.prototype.hasOwnProperty.call(ShellState, "mapHotShellCardToThreadShell") &&
    typeof ShellState.mapHotShellCardToThreadShell === "function"
  ) {
    return ShellState.mapHotShellCardToThreadShell(card);
  }
  const environmentId = EnvironmentId.make(card.environmentId);
  const threadId = ThreadId.make(card.threadId);
  const projectId = ProjectId.make(card.projectId);
  const updatedAt = DateTime.makeUnsafe(
    Number.isFinite(card.updatedAtMs) && card.updatedAtMs > 0 ? card.updatedAtMs : 0,
  );
  const status =
    card.status === "waiting" ? "waiting" : card.status === "active" ? "running" : "idle";
  const wireShell: OrchestrationV2ThreadShell = {
    id: threadId,
    projectId,
    title: card.title,
    providerInstanceId: FALLBACK_HOT_SHELL_PROVIDER,
    modelSelection: {
      instanceId: FALLBACK_HOT_SHELL_PROVIDER,
      model: FALLBACK_HOT_SHELL_MODEL,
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
    latestVisibleMessage:
      card.preview !== undefined && card.preview.length > 0
        ? {
            id: MessageId.make(`hot-shell:${card.threadId}`),
            role: "assistant",
            text: card.preview,
            updatedAt,
          }
        : null,
    latestUserMessageAt: updatedAt,
    hasActionableProposedPlan: card.status === "waiting",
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

const baseSteadyNavigationThreadShellsAtom = createEnvironmentThreadShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  snapshotAtom: steadyShells.snapshotAtom,
}).navigationThreadShellsAtom;

/**
 * The threads that lists arrange across ALL enabled environments so cached threads from
 * machines 4..30 stay visible in Home, BotsTab, and Machine Pill filtering while live
 * anti-flicker steady-shell tracking stays scoped to MAX_LIVE_MACHINES. On Frame 0 before
 * live/L2 shells populate, falls back to synthesized rows from `hotShellSnapshotAtom.cards`.
 */
export const steadyNavigationThreadShellsAtom = Atom.make(
  (get): ReadonlyArray<EnvironmentThreadShell> => {
    const shells = get(baseSteadyNavigationThreadShellsAtom);
    if (shells.length > 0) {
      return shells;
    }
    if (
      Object.prototype.hasOwnProperty.call(ShellState, "hotShellThreadShellsAtom") &&
      ShellState.hotShellThreadShellsAtom !== undefined
    ) {
      const cached = get(ShellState.hotShellThreadShellsAtom);
      if (cached.length > 0) {
        return cached;
      }
    } else if (
      Object.prototype.hasOwnProperty.call(ShellState, "hotShellSnapshotAtom") &&
      ShellState.hotShellSnapshotAtom !== undefined
    ) {
      const hotShell = get(ShellState.hotShellSnapshotAtom);
      if (hotShell !== null && hotShell.cards.length > 0) {
        return [...hotShell.cards]
          .sort((left, right) => right.updatedAtMs - left.updatedAtMs)
          .map(synthesizeHotShellCardFallback);
      }
    }
    return shells;
  },
).pipe(Atom.withLabel("mobile-steady-navigation-thread-shells"));

/**
 * Loads a bounded L2 SQLite tail page (default LIMIT 50) of cached thread detail snapshots
 * for fast lazy cache hydration.
 */
export const loadCachedThreadTailPage = createRuntimeCommand(connectionAtomRuntime, {
  label: "mobile:threads:load-cached-tail-page",
  execute: hydrateCachedThreadTailPage,
});

const GOAT2_THREAD_CURSOR_KEY_PREFIX = "goat2:thread-cursor:";
const MAX_CACHED_THREAD_TAIL_ENTRIES = 200;

export interface PersistedThreadWireCursor {
  readonly epoch: string;
  readonly seq: number;
}

export interface CachedThreadBootstrapState {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly persistedCursor: PersistedThreadWireCursor | null;
  readonly cachedSnapshot: OrchestrationV2ThreadDetailSnapshot | null;
  readonly cachedUpdatedAt: number | null;
  readonly tailHydrated: boolean;
}

export const cachedThreadTailEntriesAtom = Atom.make<ReadonlyMap<string, CachedThreadTailEntry>>(
  new Map(),
).pipe(Atom.keepAlive, Atom.withLabel("mobile-cached-thread-tail-entries"));

const hydratedTailEnvironments = new Set<EnvironmentId>();
const inFlightTailHydrations = new Map<EnvironmentId, Promise<CachedThreadTailPage | null>>();

export function readPersistedThreadWireCursorSync(
  environmentId: EnvironmentId,
  threadId: ThreadId,
  kv: HotShellKvStore = defaultHotShellKvStore,
): PersistedThreadWireCursor | null {
  try {
    const raw = kv.getStringSync(`${GOAT2_THREAD_CURSOR_KEY_PREFIX}${environmentId}:${threadId}`);
    if (raw === null || raw.trim() === "") return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) return null;
    const record = parsed as Record<string, unknown>;
    if (
      typeof record.epoch !== "string" ||
      typeof record.seq !== "number" ||
      !Number.isFinite(record.seq)
    ) {
      return null;
    }
    return { epoch: record.epoch, seq: record.seq };
  } catch {
    return null;
  }
}

/**
 * Hydrates a single bounded L2 SQLite tail page for `environmentId`, deduplicated per
 * environment so opening multiple threads never spams SQLite.
 */
export function hydrateEnvironmentThreadTailCache(
  environmentId: EnvironmentId,
  options?: {
    readonly registry?: AtomRegistry.AtomRegistry;
    readonly limit?: number;
    readonly force?: boolean;
  },
): Promise<CachedThreadTailPage | null> {
  if (!options?.force && hydratedTailEnvironments.has(environmentId)) {
    return Promise.resolve(null);
  }
  const existing = !options?.force ? inFlightTailHydrations.get(environmentId) : undefined;
  if (existing !== undefined) {
    return existing;
  }

  const registry = options?.registry ?? appAtomRegistry;
  const run = Promise.resolve()
    .then(() =>
      loadCachedThreadTailPage.run(registry, {
        environmentId,
        ...(options?.limit !== undefined ? { limit: options.limit } : {}),
      }),
    )
    .then((result) => {
      if (result._tag !== "Success") {
        return null;
      }
      hydratedTailEnvironments.add(environmentId);
      const page = result.value;
      if (page.entries.length > 0) {
        const next = new Map(registry.get(cachedThreadTailEntriesAtom));
        for (const entry of page.entries) {
          const key = scopedThreadKey(entry.environmentId, entry.threadId);
          next.delete(key);
          next.set(key, entry);
        }
        while (next.size > MAX_CACHED_THREAD_TAIL_ENTRIES) {
          const oldest = next.keys().next().value;
          if (oldest === undefined) break;
          next.delete(oldest);
        }
        registry.set(cachedThreadTailEntriesAtom, next);
      }
      return page;
    })
    .catch(() => null)
    .finally(() => {
      if (inFlightTailHydrations.get(environmentId) === run) {
        inFlightTailHydrations.delete(environmentId);
      }
    });

  inFlightTailHydrations.set(environmentId, run);
  return run;
}

/**
 * Reads any synchronously persisted thread cursor and L2 tail-cached snapshot for a thread.
 */
export function getCachedThreadBootstrapState(
  environmentId: EnvironmentId,
  threadId: ThreadId,
  options?: {
    readonly registry?: Pick<AtomRegistry.AtomRegistry, "get">;
    readonly kv?: HotShellKvStore;
  },
): CachedThreadBootstrapState {
  const registry = options?.registry ?? appAtomRegistry;
  const kv = options?.kv ?? defaultHotShellKvStore;
  const tailEntry = registry
    .get(cachedThreadTailEntriesAtom)
    .get(scopedThreadKey(environmentId, threadId));
  return {
    environmentId,
    threadId,
    persistedCursor: readPersistedThreadWireCursorSync(environmentId, threadId, kv),
    cachedSnapshot: tailEntry?.snapshot ?? null,
    cachedUpdatedAt: tailEntry?.updatedAt ?? null,
    tailHydrated: hydratedTailEnvironments.has(environmentId),
  };
}

export function resetCachedThreadTailHydrationForTests(
  registry: Pick<AtomRegistry.AtomRegistry, "set"> = appAtomRegistry,
): void {
  hydratedTailEnvironments.clear();
  inFlightTailHydrations.clear();
  registry.set(cachedThreadTailEntriesAtom, new Map());
}
export const childThreadApprovalsAtom = createChildThreadApprovalsAtom({
  childThreadInputsAtom: environmentThreadShells.childThreadInputsAtom,
  pendingRequestsAtom: environmentThreadDetails.pendingRequestsAtom,
});

let previousLaunchSubagentRows: ReadonlyArray<LaunchSubagentRow> = [];
/** Subagents, for folding work they launched under the row that owns them. */
export const launchSubagentRowsAtom = Atom.make((get) => {
  previousLaunchSubagentRows = projectLaunchSubagentRows(
    previousLaunchSubagentRows,
    get(environmentThreadShells.threadShellsAtom),
  );
  return previousLaunchSubagentRows;
}).pipe(Atom.withLabel("mobile-launch-subagent-rows"));

export const decisionInbox = createDecisionInboxAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  threadShellsAtom: environmentThreadShells.threadShellsAtom,
  presentationAtom: environmentPresentations.presentationAtom,
  details: environmentThreadDetails,
  feedAtom: serverEnvironment.decisionFeed,
});
// Long enough for the opened screen to subscribe; its subscription keeps the thread after this.
const OPENING_THREAD_HOLD_MS = 3_000;

/**
 * Starts loading a thread being opened before its screen renders and subscribes, which
 * otherwise waits for navigation to commit.
 */
export function startOpeningEnvironmentThread(environmentId: EnvironmentId, threadId: ThreadId) {
  recordMachineFocus(appAtomRegistry, environmentId);
  void hydrateEnvironmentThreadTailCache(environmentId, { registry: appAtomRegistry });
  // A thread whose creation is still queued would load as not found and stay deleted;
  // the opened screen loads it once creation is delivered.
  const { detailRef } = selectThreadCreationDetail({
    threadRef: { environmentId, threadId },
    threadKey: scopedThreadKey(environmentId, threadId),
    queuedMessagesByThreadKey: appAtomRegistry.get(
      threadOutboxManager.queuedMessagesByThreadKeyAtom,
    ),
    outcomes: appAtomRegistry.get(pendingThreadCreationOutcomesAtom),
  });
  if (detailRef === null) return;
  const release = appAtomRegistry.mount(
    environmentThreads.stateAtom(detailRef.environmentId, detailRef.threadId),
  );
  setTimeout(release, OPENING_THREAD_HOLD_MS);
}

const EMPTY_THREAD_STATE_ATOM = Atom.make(AsyncResult.success(EMPTY_ENVIRONMENT_THREAD_STATE)).pipe(
  Atom.withLabel("mobile-environment-thread:empty"),
);

export function useEnvironmentThread(
  environmentId: EnvironmentId | null,
  threadId: ThreadId | null,
): EnvironmentThreadState {
  const result = useAtomValue(
    environmentId !== null && threadId !== null
      ? createdThreadStateAtom(environmentId, threadId)
      : EMPTY_THREAD_STATE_ATOM,
  );
  const state = Option.getOrElse(
    AsyncResult.value(result),
    () => EMPTY_ENVIRONMENT_THREAD_STATE,
  ) as EnvironmentThreadState;
  return state;
}

/** Whether this app is live on that environment now; a prepared connection may still be opening. */
export function useEnvironmentLive(environmentId: EnvironmentId | null, fallback: EnvironmentId) {
  const status = useAtomValue(
    ShellState.environmentShell.stateValueAtom(environmentId ?? fallback),
  ).status;
  return environmentId !== null && status === "live";
}
