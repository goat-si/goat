import { BOT_CHAT_UNAVAILABLE } from "@goat2/client-runtime/goatBot";
import { setThreadComposerError } from "./thread-composer-error";
import { clearDeletedThreadDraft } from "./clearDeletedThreadDraft";
import { EnvironmentSupervisor } from "@goat2/client-runtime/connection";
import { createDecisionInboxAtoms } from "@goat2/client-runtime/state/decision-inbox";
import { createChildThreadApprovalsAtom } from "@goat2/client-runtime/state/thread-requests";
import { createEnvironmentCommand } from "@goat2/client-runtime/state/runtime";
import { useAtomValue } from "@effect/atom-react";
import { parseThreadKey, threadKey } from "@goat2/client-runtime/state/entities";
import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/models";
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
} from "@goat2/client-runtime/state/threads";
import {
  type BotProfile,
  EnvironmentId,
  type OrchestrationV2ShellSnapshot,
  type RunId,
  type ThreadId,
} from "@goat2/contracts";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity";

import { environmentCatalog } from "../connection/catalog";
import { loadCachedShellSnapshot } from "./cachedShellLoad";
import type { CachedThreadTailEntry } from "../connection/environment-cache-store";
import { clearCachedThreadTails, evictCachedThreadTails, hydrateEnvironmentThreadTailCache } from "./threadTailCache";
import { connectionAtomRuntime } from "../connection/runtime";
import {
  connectionRefusedAtom,
  getKeptSummaryPersistence,
  keptAtom,
  keptBotStampAtom,
  staleAtom,
} from "../features/goat-bot/keptPerComputerStore";
import { captureThreadPoolOwner, type ExpectedPoolOwner } from "./mobilePoolReadings";
import { channelEnvironment } from "./channels";
import {
  projectLaunchSubagentRows,
  type LaunchSubagentRow,
} from "../features/threads/threadListV2LaunchFold";
import { scopedThreadKey } from "../lib/scopedEntities";
import { registerMemoryWarningEviction } from "../lib/memoryWarningHooks";
import { queryDenied } from "../persistence/queryDenied";
import { environmentSession } from "./session";
import {
  expectedPoolOwner,
  loadedMobileGoatBotSelection,
  mobileGoatBotHomeEnvironmentIdAtom,
  mobileGoatBotPoolRouteAtom,
  mobileGoatBotSelectionAtom,
  mobilePreferencesAtom,
  threadBotChat,
  pickMobileGoatBotHomeEnvironment,
  poolOwnerSnapshot,
  poolProfiles,
  resolveMobileGoatBotPoolRoute,
  routeStillLive,
  toMobileGoatBotEnvironmentInputs,
  type MobilePoolRoute,
} from "./goatBotHomeEnvironment";
import { withCachedRowsForUnreadMachines } from "./homeCachedRows";
import { environmentPresentations } from "./presentation";
import {
  createConversationLeases,
  goatBotConversation,
  resolveGoatBotTarget,
  type ConversationLease,
  type GoatBotConversationReads,
  type PrepareConversationInput,
  type ResolvedGoatBotTarget,
} from "./prepare-conversation";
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
export type MobileGoalControlAction = "resume" | "pause" | "clear";
export interface MobileGoalControlInput {
  readonly threadId: ThreadId;
  readonly action: MobileGoalControlAction;
}
export interface MobileGoalControlResult {
  readonly goal?: unknown;
  readonly cleared: boolean;
}
const goalControl = createEnvironmentCommand(connectionAtomRuntime, {
  label: "thread.goalControl",
  concurrency: {
    mode: "serial",
    key: ({
      environmentId,
      input,
    }: {
      readonly environmentId: EnvironmentId;
      readonly input: MobileGoalControlInput;
    }) => `goal:${JSON.stringify([environmentId, input.threadId])}`,
  },
  execute: Effect.fn("MobileThreads.goalControl")(function* (input: MobileGoalControlInput) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Environment is not connected."));
    }
    const controlMethod = (
      session.value.client as unknown as Record<
        string,
        ((payload: unknown) => Effect.Effect<MobileGoalControlResult, unknown>) | undefined
      >
    )["goat2.goalControl"];
    if (typeof controlMethod !== "function") {
      return yield* Effect.fail(new Error("Goal control is unavailable on this connection."));
    }
    return yield* controlMethod({
      threadId: input.threadId,
      action: input.action,
    }).pipe(
      Effect.mapError((error) => (error instanceof Error ? error : new Error(String(error)))),
    );
  }),
});
interface MobilePersistenceControlInput {
  readonly threadId: ThreadId;
  readonly action: "resume" | "pause";
  readonly expectedRunId: RunId;
}
const persistenceControl = createEnvironmentCommand(connectionAtomRuntime, {
  label: "thread.persistenceControl",
  execute: Effect.fn("MobileThreads.persistenceControl")(function* (input: MobilePersistenceControlInput) {
    const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
    const session = yield* SubscriptionRef.get(supervisor.session);
    if (Option.isNone(session)) {
      return yield* Effect.fail(new Error("Environment is not connected."));
    }
    const client = session.value.client as {
      readonly "goat2.persistenceControl"?: (payload: MobilePersistenceControlInput) => Effect.Effect<void, Error>;
    };
    const control = client["goat2.persistenceControl"];
    if (!control) return yield* Effect.fail(new Error("Persistence control is unavailable."));
    return yield* control(input);
  }),
});
export function mobileThreadBotChat(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  threadId: string,
  captured: ExpectedPoolOwner | null | undefined,
) {
  if (captured === undefined && routeStillLive(undefined, environmentId)) return undefined;
  if (registry.get(connectionRefusedAtom(environmentId))) return null;
  const entries = toMobileGoatBotEnvironmentInputs(registry.get(environmentPresentations.presentationsAtom));
  return threadBotChat(entries, environmentId, threadId, captured);
}

// Direct turns (voice, resume, cloud retry) share this path with the durable outbox.
// A worker may carry botId too. Only the bot card marks a conversation.
type MobileTurn = Parameters<typeof baseThreadEnvironment.startTurn.run>[1] & {
  readonly queuedBotChat?: {
    readonly owner: ExpectedPoolOwner | null | undefined;
    readonly botSession: boolean;
  };
};
const startTurn = {
  label: baseThreadEnvironment.startTurn.label,
  run(registry: AtomRegistry.AtomRegistry, target: MobileTurn) {
    const { environmentId, input, queuedBotChat } = target;
    const ref = { environmentId, threadId: input.threadId };
    if (
      input.bootstrap ||
      (!queuedBotChat?.botSession && !registry.get(environmentThreadShells.threadShellAtom(ref))?.source.botSession)
    ) {
      return baseThreadEnvironment.startTurn.run(registry, { environmentId, input });
    }
    const owner = queuedBotChat ? queuedBotChat.owner : captureThreadPoolOwner(environmentId);
    const botChat = mobileThreadBotChat(registry, environmentId, input.threadId, owner);
    const turn = baseThreadEnvironment.startTurn.run(registry, { environmentId, input: { ...input, botChat } });
    if (queuedBotChat || botChat === undefined) return turn;
    // Direct sends have no outbox row to surface a refusal.
    return turn.then(result => {
      if (AsyncResult.isFailure(result)) {
        const error = Cause.squash(result.cause);
        if (error instanceof Error && error.message === BOT_CHAT_UNAVAILABLE) {
          setThreadComposerError(scopedThreadKey(environmentId, input.threadId), error.message);
        }
      }
      return result;
    });
  },
};

export const threadEnvironment = {
  ...baseThreadEnvironment,
  startTurn,
  loadEarlierHistory,
  goalControl,
  persistenceControl,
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
export function createdThreadStateAtom(environmentId: EnvironmentId, threadId: ThreadId) {
  return createdThreadStateFamily(threadKey({ environmentId, threadId }));
}

export const environmentThreadDetails = createEnvironmentThreadDetailAtoms(createdThreadStateAtom);
const loadedCachedShellSnapshots = new Map<EnvironmentId, OrchestrationV2ShellSnapshot>();

/**
 * Read-only L2 cached shell snapshot loader for sleeping peers outside `MAX_LIVE_MACHINES = 3`.
 * Keeps `steadyShells` isolated from `stateAtom` and avoids mounting `environmentShell.stateAtom`
 * from `steadyShells`, while `Atom.keepAlive` + `loadedCachedShellSnapshots` retain the loaded
 * snapshot across tab/route unmounts so returning to Home or Bots never flashes empty rows or
 * re-runs SQLite reads. Reads go through the hydration slot: the viewed machine first, the rest
 * one at a time.
 */
const shellReadGeneration = Atom.family((_id: EnvironmentId) => Atom.make(0).pipe(Atom.keepAlive));
export const cachedShellSnapshotAtom = Atom.family((environmentId: EnvironmentId) => {
  const source = Atom.make((get) => {
    const generation = get(shellReadGeneration(environmentId));
    const registry = get.registry;
    return connectionAtomRuntime.atom(loadCachedShellSnapshot(
      environmentId, loadedCachedShellSnapshots, undefined,
      () => registry.get(shellReadGeneration(environmentId)) === generation,
    ));
  });
  return Atom.make((get) =>
    AsyncResult.getOrElse(get(get(source)), () => loadedCachedShellSnapshots.get(environmentId) ?? null),
  ).pipe(Atom.keepAlive, Atom.withLabel(`mobile-cached-shell-snapshot:${environmentId}`));
});

const steadyShells = createScopedSteadyShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  focusedIdAtom: focusedMachineIdAtom,
  pinnedIdsAtom: pinnedMachineIdsAtom,
  recentIdsAtom: recentMachineIdsAtom,
  snapshotAtom: threadEnvironment.snapshotAtom,
  cachedSnapshotAtom: cachedShellSnapshotAtom,
  shellStateAtom: ShellState.environmentShell.stateValueAtom,
  rowActionsAtom: threadEnvironment.rowActionsAtom,
  connectionStateAtom: environmentCatalog.stateAtom,
  maxLiveMachines: MAX_LIVE_MACHINES,
});
/**
 * Every thread list, point read and inbox on the phone reads shells through the steady window: live for at most
 * MAX_LIVE_MACHINES machines (the focused one first), the last shown or cached snapshot for every other machine.
 * Reading threadEnvironment.snapshotAtom here mounted the live shell stream of every enabled machine as soon as
 * Home read the subagent rows or the decision inbox, whatever the cap.
 */
export const environmentThreadShells = createEnvironmentThreadShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  snapshotAtom: steadyShells.snapshotAtom,
  goatBotListedWork: channelEnvironment.listedBotWork,
  goatBotHomeWork: channelEnvironment.homeCurrentOpenableWorkByEnvironment,
  goatBotHomeEnvironmentId: mobileGoatBotHomeEnvironmentIdAtom,
});
/**
 * Live connection/focus window capped at MAX_LIVE_MACHINES = 3 (1 focused + <= 2 pinned/recent).
 * Used strictly for live connection/focus scoping rather than truncating displayed threads.
 */
export { hotShellSnapshotAtom } from "./shell";
export const steadyLiveMachineIdsAtom = steadyShells.liveMachineIdsAtom;
export const steadyShellsHoldingAtom = steadyShells.holdingAtom;

const baseSteadyNavigationThreadShellsAtom = createEnvironmentThreadShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  snapshotAtom: steadyShells.snapshotAtom,
}).navigationThreadShellsAtom;

let previousSteadyNavigationShells: ReadonlyArray<EnvironmentThreadShell> = [];
/**
 * The threads that lists arrange across ALL enabled environments so cached threads from
 * machines 4..30 stay visible in Home, BotsTab, and Machine Pill filtering while live
 * anti-flicker steady-shell tracking stays scoped to MAX_LIVE_MACHINES. A machine whose shell
 * is not read yet (Frame 0, a pending or failed cache read) shows its rows synthesized from
 * `hotShellThreadShellsAtom`.
 */
export const steadyNavigationThreadShellsAtom = Atom.make(
  (get): ReadonlyArray<EnvironmentThreadShell> => {
    const shells = get(baseSteadyNavigationThreadShellsAtom);
    const cachedAtom = ShellState.hotShellThreadShellsAtom;
    if (cachedAtom === undefined) return shells;
    const cached = get(cachedAtom);
    const borrowing = new Map<EnvironmentId, boolean>();
    const mayBorrow = (environmentId: EnvironmentId): boolean => {
      const known = borrowing.get(environmentId);
      if (known !== undefined) return known;
      const catalog = get(environmentCatalog.catalogValueAtom);
      const entry = catalog.entries.get(environmentId);
      // Not in the machine list yet (the first frames): its cached rows show. A disabled machine,
      // or one whose shell was read, shows only what it has now.
      const borrows =
        entry === undefined
          ? !catalog.isReady
          : entry.enabled &&
            entry.unsupportedReason === undefined &&
            get(steadyShells.snapshotAtom(environmentId)) === null;
      borrowing.set(environmentId, borrows);
      return borrows;
    };
    const next = withCachedRowsForUnreadMachines(shells, cached, mayBorrow);
    if (
      next.length === previousSteadyNavigationShells.length &&
      next.every((thread, index) => thread === previousSteadyNavigationShells[index])
    ) {
      return previousSteadyNavigationShells;
    }
    previousSteadyNavigationShells = next;
    return next;
  },
).pipe(Atom.withLabel("mobile-steady-navigation-thread-shells"));

export {
  loadCachedThreadTailPage,
  MAX_CACHED_THREAD_TAIL_ENTRIES,
  type PersistedThreadWireCursor,
  type CachedThreadBootstrapState,
  cachedThreadTailEntriesAtom,
  readPersistedThreadWireCursorSync,
  hydrateEnvironmentThreadTailCache,
  getCachedThreadBootstrapState,
  resetCachedThreadTailHydrationForTests,
} from "./threadTailCache";

export function clearMobileThreadCache(
  environmentId: EnvironmentId,
  registry: AtomRegistry.AtomRegistry = appAtomRegistry,
) {
  clearCachedThreadTails(environmentId, registry);
  loadedCachedShellSnapshots.delete(environmentId);
  registry.update(shellReadGeneration(environmentId), (previous) => previous + 1);
}

/**
 * Drops the kept thread detail snapshots of every thread no screen shows now (its detail state has no listener),
 * for a memory warning. A machine that lost some reads its page again when one of its threads opens next.
 */
export function evictInactiveCachedThreadTails(
  registry: AtomRegistry.AtomRegistry = appAtomRegistry,
  isActive: (entry: CachedThreadTailEntry) => boolean = (entry) =>
    Option.isSome(readValidObservedAtom(registry, environmentThreads.stateAtom(entry.environmentId, entry.threadId))),
): number {
  return evictCachedThreadTails(registry, isActive);
}

registerMemoryWarningEviction(() => {
  evictInactiveCachedThreadTails();
});

export const childThreadApprovalsAtom = createChildThreadApprovalsAtom({
  childThreadInputsAtom: environmentThreadShells.childThreadInputsAtom,
  pendingRequestsAtom: environmentThreadDetails.pendingRequestsAtom,
});

let previousLaunchSubagentRows: ReadonlyArray<LaunchSubagentRow> = [];
/** Subagents, for folding work they launched under the row that owns them. */
export const launchSubagentRowsAtom = Atom.make((get) => {
  previousLaunchSubagentRows = projectLaunchSubagentRows(
    previousLaunchSubagentRows,
    get(environmentThreadShells.quietThreadShellsAtom),
  );
  return previousLaunchSubagentRows;
}).pipe(Atom.withLabel("mobile-launch-subagent-rows"));

/** Follow the same connected hosts as the decision feed, without requesting any extra threads. */
export const pendingDecisionFeedAtom = Atom.make((get) => {
  for (const [id, entry] of get(environmentCatalog.catalogValueAtom).entries) {
    if (entry.enabled && get(environmentPresentations.presentationAtom(id))?.connection.phase === "connected" &&
      get(serverEnvironment.decisionFeedPending(id))) return true;
  }
  return false;
});
/**
 * The shell each machine's decision count reads. A connected machine without a decision feed (an older host, or one
 * whose feed has not loaded) is counted from its shells' approval and input flags alone, so it reads its live shell:
 * a cached row would hide a new ask until the machine is focused. Every other machine reads the steady window.
 */
export function createDecisionShellSnapshotAtoms(input: {
  readonly connectedAtom: (environmentId: EnvironmentId) => Atom.Atom<boolean>;
  readonly hasDecisionFeedAtom: (environmentId: EnvironmentId) => Atom.Atom<boolean>;
  readonly liveSnapshotAtom: (environmentId: EnvironmentId) => Atom.Atom<OrchestrationV2ShellSnapshot | null>;
  readonly steadySnapshotAtom: (environmentId: EnvironmentId) => Atom.Atom<OrchestrationV2ShellSnapshot | null>;
}) {
  return Atom.family((environmentId: EnvironmentId) =>
    Atom.make((get): OrchestrationV2ShellSnapshot | null =>
      get(input.connectedAtom(environmentId)) && !get(input.hasDecisionFeedAtom(environmentId))
        ? get(input.liveSnapshotAtom(environmentId))
        : get(input.steadySnapshotAtom(environmentId)),
    ).pipe(Atom.withLabel("mobile-decision-shell-snapshot:" + environmentId)),
  );
}

const decisionThreadShells = createEnvironmentThreadShellAtoms({
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  snapshotAtom: createDecisionShellSnapshotAtoms({
    connectedAtom: Atom.family((environmentId: EnvironmentId) =>
      Atom.make((get) => get(environmentPresentations.presentationAtom(environmentId))?.connection.phase === "connected"),
    ),
    hasDecisionFeedAtom: Atom.family((environmentId: EnvironmentId) =>
      Atom.make((get) => get(serverEnvironment.decisionFeed(environmentId)) !== null),
    ),
    liveSnapshotAtom: threadEnvironment.snapshotAtom,
    steadySnapshotAtom: steadyShells.snapshotAtom,
  }),
});

export const decisionInbox = createDecisionInboxAtoms({
  threadBackedDecisions: true,
  catalogValueAtom: environmentCatalog.catalogValueAtom,
  threadShellsAtom: decisionThreadShells.quietThreadShellsAtom,
  presentationAtom: environmentPresentations.presentationAtom,
  details: environmentThreadDetails,
  feedAtom: serverEnvironment.decisionFeed,
});
// Covers a slow first render of the opened screen; its own subscription keeps the conversation
// after that. At most two conversations are held this way (MAX_PREPARED_CONVERSATIONS).
const PREPARED_CONVERSATION_HOLD_MS = 10_000;

const conversationLeases = createConversationLeases({
  holdMs: PREPARED_CONVERSATION_HOLD_MS,
  open: ({ environmentId, threadId }) => {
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
    if (detailRef === null) return null;
    // Loading only: a visit is written by the screen once the conversation is seen.
    return appAtomRegistry.mount(
      environmentThreads.stateAtom(detailRef.environmentId, detailRef.threadId),
    );
  },
});

/** A generation for a conversation whose target resolves later; a newer prepare outdates it. */
export function nextConversationGeneration(): number {
  return conversationLeases.nextGeneration();
}

/** The conversations held for screens being opened, oldest tap first. */
export function preparedConversations(): ReadonlyArray<ConversationLease> {
  return conversationLeases.held();
}

/** Releases every conversation held for a screen being opened. */
export function cancelPreparedConversations(): void {
  conversationLeases.cancelAll();
}

/**
 * Starts loading a thread or GOAT Bot conversation being opened before its screen renders and
 * subscribes, which otherwise waits for navigation to commit. Repeated taps share one lease.
 */
export function prepareConversation(input: PrepareConversationInput): ConversationLease | null {
  if (conversationLeases.isStale(input.generation)) return null;
  // The chat lease loads its own cached snapshot. The broader SQLite page is for Threads only.
  if (input.destination === "thread") {
    recordMachineFocus(appAtomRegistry, input.environmentId);
    void hydrateEnvironmentThreadTailCache(input.environmentId, { registry: appAtomRegistry });
  }
  return conversationLeases.prepare(input);
}

/** Starts loading a thread being opened; see `prepareConversation`. */
export function startOpeningEnvironmentThread(environmentId: EnvironmentId, threadId: ThreadId) {
  prepareConversation({ destination: "thread", environmentId, threadId });
}

function hasActiveListener(
  node: AtomRegistry.Node<unknown>,
  visited = new Set<AtomRegistry.Node<unknown>>(),
): boolean {
  if (node.listeners.size > 0) return true;
  if (visited.has(node)) return false;
  visited.add(node);
  for (const child of node.children) {
    if (child.currentState() !== "removed" && hasActiveListener(child, visited)) return true;
  }
  return false;
}

/**
 * Passively reads an atom only if its registry node exists, has an active listener path, and is
 * currently valid in Effect 4.1.3 (never mounts unmounted atoms, triggers RPCs, or returns stale Success).
 */
export function readValidObservedAtom<A>(
  registry: Pick<AtomRegistry.AtomRegistry, "getNodes">,
  atom: Atom.Atom<A> | null | undefined,
): Option.Option<A> {
  if (!atom) return Option.none();
  const node = registry.getNodes().get(atom) as AtomRegistry.Node<A> | undefined;
  if (node === undefined) return Option.none();
  if (node.currentState() !== "valid") return Option.none();
  if (!hasActiveListener(node)) return Option.none();
  return node.valueOption();
}

function readPassivePresentations(registry: AtomRegistry.AtomRegistry) {
  return Option.getOrNull(readValidObservedAtom(registry, environmentPresentations.presentationsAtom));
}

function readPassiveSelection(registry: AtomRegistry.AtomRegistry) {
  const direct = Option.getOrNull(readValidObservedAtom(registry, mobileGoatBotSelectionAtom));
  if (direct !== null) return direct;
  const prefs = Option.getOrNull(readValidObservedAtom(registry, mobilePreferencesAtom));
  return prefs !== null ? loadedMobileGoatBotSelection(prefs) : null;
}

function environmentStampValid(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
): boolean {
  const stamp = registry.get(keptBotStampAtom(environmentId));
  if (stamp === null) return true;
  if (stamp.expires <= Date.now()) return false;
  const pairing = getKeptSummaryPersistence(registry)?.pairingAtom?.(environmentId);
  const scope = pairing && registry.get(pairing);
  return scope == null || scope === stamp.scope;
}

function listBotsAtomFor(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  owner?: ReturnType<typeof expectedPoolOwner>,
) {
  const presentations = readPassivePresentations(registry);
  if (presentations === null) return null;
  const capabilities = presentations.get(environmentId)?.serverConfig?.environment.capabilities;
  const supportsMembers = capabilities?.goatBotMembers === true;
  return channelEnvironment.listBots({
    environmentId,
    input: {
      ...(supportsMembers ? { includeDeleted: true } : {}),
      ...(owner ? { expectedPoolOwner: owner } : {}),
    },
  });
}

function listBotsPassivelyDenied(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
  owner?: ReturnType<typeof expectedPoolOwner>,
): boolean {
  const atom = listBotsAtomFor(registry, environmentId, owner);
  if (atom === null) return false;
  const node = registry.getNodes().get(atom) as
    | AtomRegistry.Node<AsyncResult.AsyncResult<unknown, unknown>>
    | undefined;
  if (node === undefined) return false;
  const current = Option.getOrNull(node.valueOption());
  return current !== null && current._tag === "Failure" && queryDenied(Cause.squash(current.cause));
}

function environmentReadableBase(
  registry: AtomRegistry.AtomRegistry,
  environmentId: EnvironmentId,
): boolean {
  const catalog = Option.getOrNull(
    readValidObservedAtom(registry, environmentCatalog.catalogValueAtom),
  );
  if (catalog === null || !catalog.entries.has(environmentId)) return false;
  if (registry.get(connectionRefusedAtom(environmentId))) return false;
  if (registry.get(staleAtom("bots", environmentId)) !== null) return false;
  return environmentStampValid(registry, environmentId);
}

/** Fail-closed reads wired to an AtomRegistry (parameterized for deterministic Effect 4.1.3 tests). */
export function createAppGoatBotReads(
  registry: AtomRegistry.AtomRegistry = appAtomRegistry,
): GoatBotConversationReads<MobilePoolRoute> {
  const passivePoolRoute = (): MobilePoolRoute | null | undefined => {
    const direct = readValidObservedAtom(registry, mobileGoatBotPoolRouteAtom);
    if (Option.isSome(direct)) return direct.value;
    const presentations = readPassivePresentations(registry);
    const selection = readPassiveSelection(registry);
    if (presentations === null || selection == null) return null;
    return resolveMobileGoatBotPoolRoute(
      toMobileGoatBotEnvironmentInputs(presentations),
      selection.botRef,
      selection.pickedEnvironmentId,
      poolOwnerSnapshot(),
    );
  };
  const passiveHomeEnvId = (): EnvironmentId | null => {
    const direct = readValidObservedAtom(registry, mobileGoatBotHomeEnvironmentIdAtom);
    if (Option.isSome(direct)) return direct.value;
    const presentations = readPassivePresentations(registry);
    const selection = readPassiveSelection(registry);
    if (presentations === null || selection == null) return null;
    return (
      pickMobileGoatBotHomeEnvironment(
        toMobileGoatBotEnvironmentInputs(presentations),
        selection.botRef,
        selection.pickedEnvironmentId,
        poolOwnerSnapshot(),
      )?.environmentId ?? null
    );
  };
  const canReadStandalone = (environmentId: EnvironmentId) =>
    routeStillLive(undefined, environmentId) &&
    environmentReadableBase(registry, environmentId) &&
    !listBotsPassivelyDenied(registry, environmentId);
  return {
    mainBotRef: () => readPassiveSelection(registry)?.botRef,
    homeEnvironmentId: passiveHomeEnvId,
    poolRoute: passivePoolRoute,
    membersSupported: (environmentId) => {
      const capabilities = readPassivePresentations(registry)?.get(environmentId)?.serverConfig?.environment.capabilities;
      return capabilities?.goatBotMembers === true && capabilities.goatBotProfiles !== false;
    },
    pendingMemberSource: (source) => {
      const environmentId = EnvironmentId.make(source);
      const presentations = readPassivePresentations(registry);
      const entry = presentations?.get(environmentId);
      if (!entry || entry.serverConfig != null || !canReadStandalone(environmentId)) return false;
      const home = passiveHomeEnvId();
      if (home !== null) return home === environmentId;
      const selection = readPassiveSelection(registry);
      return presentations?.size === 1 && selection != null &&
        selection.botRef === null && selection.pickedEnvironmentId === null;
    },
    canReadStandalone,
    canOperateBot: (environmentId) => {
      if (!environmentReadableBase(registry, environmentId)) return false;
      const catalogState = Option.getOrNull(
        readValidObservedAtom(registry, environmentCatalog.stateAtom(environmentId)),
      );
      if (catalogState === null || !AsyncResult.isSuccess(catalogState) || catalogState.waiting) {
        return false;
      }
      const sessionState = Option.getOrNull(
        readValidObservedAtom(registry, environmentSession.sessionStateAtom(environmentId)),
      );
      if (sessionState === null || !AsyncResult.isSuccess(sessionState) || sessionState.waiting) {
        return false;
      }
      return (
        registry.get(channelEnvironment.ensureBot.permissionAtom(environmentId)) === true &&
        registry.get(channelEnvironment.ingest.permissionAtom(environmentId)) === true
      );
    },
    livePoolBots: (route) => {
      if (!routeStillLive(route, route.environmentId)) return null;
      if (!environmentReadableBase(registry, route.environmentId)) return null;
      const catalog = Option.getOrNull(
        readValidObservedAtom(registry, environmentCatalog.catalogValueAtom),
      );
      if (
        route.sourceId !== route.environmentId &&
        (catalog === null ||
          !catalog.entries.has(route.sourceId) ||
          registry.get(connectionRefusedAtom(route.sourceId)))
      ) {
        return null;
      }
      const owner = expectedPoolOwner(route.owner);
      const listAtom = listBotsAtomFor(registry, route.environmentId, owner);
      if (listAtom === null) return null;
      const result = Option.getOrNull(readValidObservedAtom(registry, listAtom));
      if (result === null || result._tag !== "Success" || result.waiting) return null;
      return poolProfiles(route, result.value.bots);
    },
    // As useKeptPerComputer: prefer an already-settled live listBots result before its persistence
    // effect writes keptAtom so B->C remaps, thread remaps, and deletions take effect immediately;
    // return nothing for a computer that left, refuses this phone, or has a denied bot-list read.
    keptBots: (environmentId) => {
      if (!environmentReadableBase(registry, environmentId)) return null;
      if (listBotsPassivelyDenied(registry, environmentId)) return null;
      const listAtom = listBotsAtomFor(registry, environmentId);
      if (listAtom !== null) {
        const liveResult = Option.getOrNull(readValidObservedAtom(registry, listAtom));
        if (liveResult !== null && liveResult._tag === "Success" && !liveResult.waiting) {
          return liveResult.value.bots;
        }
      }
      const kept = registry.get(keptAtom("bots", environmentId)) as {
        readonly bots?: ReadonlyArray<BotProfile>;
      } | null;
      return kept?.bots ?? null;
    },
  };
}

const appGoatBotReads: GoatBotConversationReads<MobilePoolRoute> = createAppGoatBotReads();

/** Passively reads the current GOAT Bot target context without mounting or evaluating cold atoms. */
export function readPassiveGoatBotTargetContext(
  registry: AtomRegistry.AtomRegistry = appAtomRegistry,
): {
  readonly homeEnvironmentId: EnvironmentId | null;
  readonly poolRoute: MobilePoolRoute | null | undefined;
  readonly poolRouteLive: boolean;
  readonly catalog: { readonly isReady: boolean; readonly entries: ReadonlyMap<EnvironmentId, unknown> } | null;
} {
  const reads = registry === appAtomRegistry ? appGoatBotReads : createAppGoatBotReads(registry);
  const poolRoute = reads.poolRoute?.();
  return {
    homeEnvironmentId: reads.homeEnvironmentId(),
    poolRoute,
    poolRouteLive:
      poolRoute === undefined || (poolRoute !== null && routeStillLive(poolRoute, poolRoute.environmentId)),
    catalog: Option.getOrNull(readValidObservedAtom(registry, environmentCatalog.catalogValueAtom)),
  };
}

/**
 * Passively resolves the destination identity of a tapped bot (independent of lease eligibility),
 * covering single-chat, multi-chat, task routes, and cross-computer standalone/pooled members.
 */
export function resolvePassiveBotTarget(
  params: { readonly taskId?: string; readonly botId?: string; readonly rosterEnvironmentId?: string } | undefined,
  registry: AtomRegistry.AtomRegistry = appAtomRegistry,
): ResolvedGoatBotTarget {
  const reads = registry === appAtomRegistry ? appGoatBotReads : createAppGoatBotReads(registry);
  return resolveGoatBotTarget(params, reads);
}

/** Whether this phone currently records a connection refusal for `environmentId`. */
export function isEnvironmentConnectionRefused(
  environmentId: EnvironmentId,
  registry: AtomRegistry.AtomRegistry = appAtomRegistry,
): boolean {
  return registry.get(connectionRefusedAtom(environmentId));
}

/**
 * Starts loading the conversation a GOAT Bot route will show (see `goatBotConversation`);
 * nothing when it cannot be known yet.
 */
export function prepareGoatBotConversation(
  params:
    | {
        readonly taskId?: string;
        readonly botId?: string;
        readonly rosterEnvironmentId?: string;
      }
    | undefined,
  reads: GoatBotConversationReads<MobilePoolRoute> = appGoatBotReads,
): ConversationLease | null {
  const conversation = goatBotConversation(params, reads);
  return conversation === null ? null : prepareConversation(conversation);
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
