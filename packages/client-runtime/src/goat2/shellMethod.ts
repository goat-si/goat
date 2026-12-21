import {
  EnvironmentId,
  ORCHESTRATION_V2_WS_METHODS,
  ProjectId,
  ThreadId,
  type OrchestrationProjectShell,
  type OrchestrationV2Command,
  type OrchestrationV2GetThreadProjectionInput,
  type OrchestrationV2GetTurnItemInput,
  type OrchestrationV2ShellStreamItem,
  type OrchestrationV2StopHeldTurnInput,
  type OrchestrationV2SubscribeShellInput,
  type OrchestrationV2SubscribeThreadInput,
  type OrchestrationV2ThreadForkInput,
  type OrchestrationV2ThreadLaunchInput,
  type OrchestrationV2ThreadShell,
} from "@goat2/contracts";
import {
  applyCardCursorCaughtUp,
  foldInboxSnapshot,
  GOAT2_CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY,
  GOAT2_FLEET_THREAD_PAGES_CAPABILITY,
  GOAT2_LAUNCH_PAGES_CAPABILITY,
  isStaleCardUpdate,
  removeRemoteFromCardCursor,
  type InboxPartial,
} from "@goat2/client";
import type { CardCursor, DecisionItem, MachineRef, Project, ThreadCard } from "@goat2/contracts-rs";
import { Cause, Deferred, Effect, Exit, Queue, Stream } from "effect";
import {
  applyGoat2BotChanged,
  applyGoat2BotRemoved,
  beginGoat2BotsSync,
  goat2HubRoster,
  clearGoat2Bots,
  endGoat2BotsSync,
  markGoat2BotsSnapshotReady,
  notifyGoat2BotTaskChange,
} from "./botMethods.ts";
import {
  controlGoat2Goal,
  controlGoat2Persistence,
  dispatchGoat2Command,
  forkGoat2Thread,
  getGoat2TurnItem,
  GOAT2_GOAL_CONTROL_METHOD,
  GOAT2_PERSISTENCE_CONTROL_METHOD,
  launchGoat2Thread,
  stopGoat2HeldTurn,
  type Goat2GoalControlInput,
} from "./commandMethod.ts";
import { registerGoat2DecisionMethods } from "./decisionMethod.ts";
import type { HostFrame } from "./frames.ts";
import { encodeRemoteMachineThreadId, rememberRemoteMachine, REMOTE_MACHINE_ID_PREFIX, wireThread } from "./remoteThreadIdentity.ts";
import { bindProjectPages, projectCardPagerFor, withProjectSelection } from "./searchMethods.ts";
import { enableGoat2Push } from "./push.ts";
import {
  isPromiseLike,
  makePersistThrottle,
  makeRemoteMachineScope,
  projectShellEquals,
  SHELL_BASELINE_PERSIST_EVERY_MS,
  valuesEqual,
  type RemoteMachineScope,
} from "./shellLive.ts";
import { launcherChange, makeLauncherOwnerIndex, type LauncherOwnerIndex } from "./launcherOwner.ts";
import {
  folderProjectIdOf,
  folderProjectShell,
  indexOpenInboxByThreadId,
  isActiveChildBackgroundCard,
  isFailedStartHold,
  indexActiveBackgroundChildren,
  projectThreadShell,
  realProjectShells,
  remoteFolderProjectIdOf as remoteCardFolderProjectIdOf,
  type PlaceableProject,
} from "./shellProjection.ts";
import {
  getGoat2ThreadProjection,
  GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD,
  loadEarlierGoat2ThreadHistory,
  subscribeGoat2Thread,
  subscribeGoat2UsageLimitRecovery,
  type LoadEarlierGoat2ThreadHistoryInput,
} from "./threadMethod.ts";
import {
  clearGoat2ThreadCards,
  recordGoat2EnvironmentId,
  recordGoat2ProjectRoot,
  recordGoat2ThreadCard,
  recordGoat2ThreadCards,
  recordGoat2ThreadCardMeta,
  removeGoat2ProjectRoot,
  removeGoat2ThreadCard,
  removeGoat2ThreadMeta,
} from "./threadRegistry.ts";
import { Goat2SubscriptionError, type makeGoat2Wire } from "./wire.ts";

export const CARD_UPDATE_BATCH_MS = 250;

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type Signal =
  | { source: "page-end"; done: Deferred.Deferred<void> }
  | { source: "cards" | "projects" | "inbox"; frame: HostFrame }
  | { source: "projects-refused" | "inbox-refused" | "timeout" };

export interface Goat2ShellCursorEntry {
  cursor: CardCursor | null;
  cards: Map<string, ThreadCard>;
  realProjects: Map<string, OrchestrationProjectShell>;
  inbox: Array<DecisionItem>;
  lastSequence: number;
}

export interface Goat2ShellCursorStore {
  readonly get: (environmentId: string) => Goat2ShellCursorEntry | undefined;
  readonly set: (environmentId: string, entry: Goat2ShellCursorEntry) => void;
  readonly delete: (environmentId: string) => void;
  readonly clear: () => void;
}

export interface Goat2ShellCursorPersistence {
  readonly loadCursor: (
    environmentId: string,
  ) => CardCursor | null | undefined | Promise<CardCursor | null | undefined>;
  readonly saveCursor: (environmentId: string, cursor: CardCursor | null) => void | Promise<void>;
  readonly loadBaseline?: (
    environmentId: string,
  ) => Goat2ShellBaseline | null | undefined | Promise<Goat2ShellBaseline | null | undefined>;
  readonly saveBaseline?: (
    environmentId: string,
    baseline: Goat2ShellBaseline | null,
  ) => void | Promise<void>;
}

export interface Goat2ShellBaseline {
  readonly cursor: CardCursor;
  readonly cards: ReadonlyMap<string, ThreadCard> | ReadonlyArray<ThreadCard>;
  readonly realProjects?:
    | ReadonlyMap<string, OrchestrationProjectShell>
    | ReadonlyArray<OrchestrationProjectShell>;
  readonly inbox?: ReadonlyArray<DecisionItem>;
}

export type Goat2ShellIncludeRemotePolicy = (environmentId: string) => boolean;

export interface SubscribeGoat2ShellOptions {
  readonly cursorStore?: Goat2ShellCursorStore;
  readonly cardUpdateBatchMs?: number;
  readonly includeRemote?: boolean | "policy";
  readonly initialCards?: Goat2ShellBaseline;
  readonly loadCursor?: Goat2ShellCursorPersistence["loadCursor"];
  readonly saveCursor?: Goat2ShellCursorPersistence["saveCursor"];
  readonly loadBaseline?: Goat2ShellCursorPersistence["loadBaseline"];
  readonly saveBaseline?: Goat2ShellCursorPersistence["saveBaseline"];
}

export function createGoat2ShellCursorStore(): Goat2ShellCursorStore {
  const entries = new Map<string, Goat2ShellCursorEntry>();
  return {
    get: (environmentId) => entries.get(environmentId),
    set: (environmentId, entry) => { entries.set(environmentId, entry); },
    delete: (environmentId) => { entries.delete(environmentId); },
    clear: () => { entries.clear(); },
  };
}

const defaultShellCursorStore = createGoat2ShellCursorStore();
const retiredOwners = new Map<string, number>();
export function retireGoat2ShellCursor(id: string): void {
  retiredOwners.set(id, (retiredOwners.get(id) ?? 0) + 1);
  defaultShellCursorStore.delete(id);
}
let defaultShellCursorPersistence: Goat2ShellCursorPersistence | null = null;
let shellIncludeRemotePolicy: Goat2ShellIncludeRemotePolicy | null = null;
const shellIncludeRemoteListeners = new Set<() => void>();

export function setDefaultGoat2ShellCursorPersistence(
  persistence: Goat2ShellCursorPersistence | null,
): void {
  defaultShellCursorPersistence = persistence;
}

/**
 * Installs an optional policy deciding which environments request relayed remote cards
 * (`includeRemote: true`) vs local-only cards (`includeRemote: false`) on `subscribeShell`.
 * Mobile sets this so Socket #1 (Home/Hub) relays the fleet while Socket #2 (direct peer)
 * subscribes local-only, avoiding 2x-3x fleet card relay floods.
 */
export function setGoat2ShellIncludeRemotePolicy(
  policy: Goat2ShellIncludeRemotePolicy | null,
): void {
  shellIncludeRemotePolicy = policy;
  notifyGoat2ShellIncludeRemotePolicyChanged();
}

/** Re-evaluates active policy-driven shell subscriptions after a Home/Hub change. */
export function notifyGoat2ShellIncludeRemotePolicyChanged(): void {
  for (const listener of shellIncludeRemoteListeners) listener();
}

function resolveShellIncludeRemote(envId: string): boolean {
  return shellIncludeRemotePolicy === null ? true : shellIncludeRemotePolicy(envId);
}

export function clearDefaultGoat2ShellCursorStoreForTests(): void {
  defaultShellCursorStore.clear();
}

/**
 * Returns local (non-remote) thread cards already cached in the live shell cursor store for
 * `environmentId`, or `null` when no live shell baseline has been established yet.
 */
export function readCachedGoat2LocalCards(
  environmentId: string,
  cursorStore: Goat2ShellCursorStore = defaultShellCursorStore,
): Readonly<Record<string, ThreadCard>> | null {
  const entry = cursorStore.get(environmentId);
  if (entry === undefined || entry.cursor === null) return null;
  const local: Record<string, ThreadCard> = {};
  for (const card of entry.cards.values()) {
    if (card.machine) continue;
    local[card.id] = card;
  }
  return local;
}

export { decodeRemoteMachineThreadId, encodeRemoteMachineThreadId } from "./remoteThreadIdentity.ts";

// A card without a project joins its checkout's folder project (folderPlacement.ts): on this machine unless a host
// project holds it, on another machine always (that machine's projects are not known here).
const remoteFolderProjectIdOf = (
  card: ThreadCard,
  realProjects: Iterable<PlaceableProject> = [],
): string | null => {
  if (!card.machine) return folderProjectIdOf(card, realProjects);
  return remoteCardFolderProjectIdOf(card, card.machine.nodeId);
};

/** The host projects' ids and roots, in a form two project lists compare by. */
const projectRootsKey = (projects: ReadonlyMap<string, PlaceableProject>): string =>
  [...projects.values()].map((project) => `${project.id}\0${project.workspaceRoot}`).sort().join("\n");

const cardStoreKey = (threadId: string, machine?: MachineRef | null): string =>
  machine ? `${machine.nodeId}\0${threadId}` : threadId;

const mapRemoteLaunchedBy = (
  launchedBy: OrchestrationV2ThreadShell["launchedBy"],
  machine: MachineRef,
  envId: string,
  launchers: RemoteMachineScope["launchers"],
): OrchestrationV2ThreadShell["launchedBy"] => {
  if (launchedBy === undefined) return undefined;
  // The launcher's machine as this phone keys it: a host names this one by its Pen 2 id, which need not be the id
  // the phone holds it by (field P0, 2026-12-06), so an unknown id falls back to where the launcher thread is. A
  // launcher id held on more than one machine keeps the id the host sent, which names no row here (fails closed).
  const owner = launchers.ownerOf(launchedBy, { machine });
  const ownerNode = owner === undefined ? launchedBy.environmentId?.trim() || machine.nodeId : owner;
  return {
    ...launchedBy,
    environmentId: EnvironmentId.make(envId),
    threadId: ownerNode === null
      ? launchedBy.threadId
      : ThreadId.make(encodeRemoteMachineThreadId(ownerNode, launchedBy.threadId)),
  };
};

const projectCard = (
  card: ThreadCard,
  byKey: ReadonlyMap<string, ThreadCard>,
  inbox: readonly DecisionItem[],
  envId: string,
  hostNodeId: string | undefined,
  localActiveChildren?: ReturnType<typeof indexActiveBackgroundChildren>,
  machineScope: RemoteMachineScope = makeRemoteMachineScope(byKey, inbox, { hostNodeId, environmentId: envId }),
  realProjects: Iterable<PlaceableProject> = [],
  localInboxByThreadId?: ReadonlyMap<string, DecisionItem>,
): OrchestrationV2ThreadShell | null => {
  const activeChildren =
    localActiveChildren ?? indexActiveBackgroundChildren(byKey.values(), hostNodeId, machineScope.launchers, envId);
  if (!card.machine) {
    return projectThreadShell(card, byKey, inbox, activeChildren, hostNodeId, realProjects, envId, localInboxByThreadId);
  }
  const { machine, ...localView } = card;
  const scopedById = machineScope.cards(machine.nodeId);
  const scopedInbox = machineScope.inbox(machine.nodeId);
  const scopedInboxByThreadId = machineScope.inboxByThreadId?.(machine.nodeId);
  const remoteParentKey = encodeRemoteMachineThreadId(machine.nodeId, localView.id);
  const remoteChildren = activeChildren.get(remoteParentKey) ?? [];
  const projected = projectThreadShell(
    localView,
    scopedById,
    scopedInbox,
    new Map([[localView.id, remoteChildren]]),
    hostNodeId,
    [],
    envId,
    scopedInboxByThreadId,
  );
  if (projected === null) return null;
  const scopedThreadId = ThreadId.make(encodeRemoteMachineThreadId(machine.nodeId, projected.id));
  const remoteFolderId = remoteFolderProjectIdOf(card);
  const scopedProjectId = ProjectId.make(
    remoteFolderId ?? `${REMOTE_MACHINE_ID_PREFIX}${encodeURIComponent(machine.nodeId)}:${projected.projectId}`,
  );
  const launchedBy = mapRemoteLaunchedBy(projected.launchedBy, machine, envId, machineScope.launchers);
  const hasCounts = card.openAsks !== undefined || card.openResends !== undefined;
  const count = (card.openAsks ?? 0) + (card.openResends ?? 0);
  const legacyKind = card.needsYou?.kind;
  const legacyWait = !hasCounts && (legacyKind === "approval" || legacyKind === "question" ||
    legacyKind === "decision" || legacyKind === "resend");
  return {
    ...projected,
    remoteMachine: machine,
    ...(launchedBy !== undefined ? { launchedBy } : {}),
    ...(hasCounts ? { remoteOpenAsks: count } : {}),
    ...(!card.fenced && !isFailedStartHold(card) && (count > 0 || legacyWait) ? { remoteNeedsYou: true } : {}),
    id: scopedThreadId,
    projectId: scopedProjectId,
    sideChatOf:
      card.sideChatOf !== undefined && card.sideChatOf !== null
        ? ThreadId.make(encodeRemoteMachineThreadId(machine.nodeId, card.sideChatOf))
        : null,
    forkedFrom:
      projected.forkedFrom?.type === "run" && card.forkedFrom != null
        ? {
            ...projected.forkedFrom,
            threadId: ThreadId.make(encodeRemoteMachineThreadId(machine.nodeId, card.forkedFrom.threadId)),
          }
        : projected.forkedFrom,
    lineage: {
      ...projected.lineage,
      parentThreadId:
        projected.lineage.parentThreadId !== null
          ? ThreadId.make(encodeRemoteMachineThreadId(machine.nodeId, projected.lineage.parentThreadId))
          : null,
      rootThreadId: ThreadId.make(
        encodeRemoteMachineThreadId(machine.nodeId, projected.lineage.rootThreadId),
      ),
    },
  };
};

const parentStoreKeysFor = (card: ThreadCard, launchers: LauncherOwnerIndex): Array<string> => {
  if (card.parent?.threadId) return [cardStoreKey(card.parent.threadId, card.machine)];
  if (
    card.launchedBy?.via === "delegate_task" &&
    card.launchedBy.threadId &&
    (card.launchedBy.kind === undefined ||
      card.launchedBy.kind === null ||
      card.launchedBy.kind === "launch")
  ) {
    if (!card.launchedBy.environmentId?.trim()) return [card.launchedBy.threadId];
    // The launcher's row as the shell keys it (launcherOwner.ts); the raw id too, for a launcher still to arrive here.
    const owner = launchers.ownerOf(card.launchedBy, { machine: null });
    const node = owner === undefined ? (card.launchedBy.environmentId ?? "").trim() : owner;
    return node === null
      ? [card.launchedBy.threadId]
      : [cardStoreKey(card.launchedBy.threadId, { nodeId: node, name: node }), card.launchedBy.threadId];
  }
  return [];
};

const dockOf = (inbox: readonly DecisionItem[], includeRemote: boolean) => {
  const docks = new Map<string, string>();
  for (const item of inbox) {
    if (!includeRemote && item.machine) continue;
    if (item.status === "open" && item.dock?.requestId) {
      docks.set(cardStoreKey(item.dock.threadId, item.machine), item.dock.requestId);
    }
  }
  return docks;
};


/**
 * v1 subscribeShell over GOAT 2 cards.
 *
 * Supports cursor-resuming reconnects (exact `afterSequence` resume, and a resume from the cards this
 * process already holds for the environment, however the last socket closed), folder-before-thread ordering,
 * and 250ms live card update coalescing (<= 4 UI updates/sec).
 */
export function subscribeGoat2Shell(
  wire: Wire,
  input: OrchestrationV2SubscribeShellInput,
  options?: SubscribeGoat2ShellOptions,
): Stream.Stream<OrchestrationV2ShellStreamItem, unknown> {
  if (options?.includeRemote === "policy") {
    if (shellIncludeRemotePolicy === null) {
      return subscribeGoat2ShellOnce(wire, input, { ...options, includeRemote: true });
    }
    let initialRosterReleased = false;
    const releaseInitialRoster = (initialRoster: ReturnType<ReturnType<typeof goat2HubRoster>["open"]>) => {
      if (initialRosterReleased) return;
      initialRosterReleased = true;
      initialRoster.answer.close();
      endGoat2BotsSync(wire);
    };
    const outerClaim = Effect.acquireRelease(
      Effect.sync(() => {
        beginGoat2BotsSync(wire);
        return goat2HubRoster(wire).open();
      }),
      (initialRoster) =>
        Effect.sync(() => {
          releaseInitialRoster(initialRoster);
        }),
    );
    return Stream.unwrap(
      Effect.flatMap(outerClaim, (initialRoster) =>
        Effect.map(wire.hello, (hello) => {
          const envId = hello.environmentId;
          let generation = 0;
          let usedInitialRoster = false;
          let policyQueue: Queue.Queue<
            readonly [generation: number, includeRemote: boolean],
            Cause.Done
          > | null = null;
          const policyStream = Stream.callback<
            readonly [generation: number, includeRemote: boolean]
          >((queue) =>
            Effect.acquireRelease(
              Effect.sync(() => {
                policyQueue = queue;
                let current = resolveShellIncludeRemote(envId);
                Queue.offerUnsafe(queue, [generation, current] as const);
                const listener = () => {
                  const nextValue = resolveShellIncludeRemote(envId);
                  if (nextValue === current) return;
                  current = nextValue;
                  generation += 1;
                  // Tombstone with cursor:null on EVERY includeRemote transition (both promotion
                  // false->true and demotion true->false) so generation N+1 bypasses both stale
                  // in-memory cursors AND persisted local-only disk baselines, runs clearGoat2ThreadCards,
                  // and performs a clean full resync for the new scope.
                  (options.cursorStore ?? defaultShellCursorStore).set(envId, {
                    cursor: null,
                    cards: new Map(),
                    realProjects: new Map(),
                    inbox: [],
                    lastSequence: 0,
                  });
                  Queue.offerUnsafe(queue, [generation, nextValue] as const);
                };
                shellIncludeRemoteListeners.add(listener);
                return listener;
              }),
              (listener) =>
                Effect.sync(() => {
                  shellIncludeRemoteListeners.delete(listener);
                  policyQueue = null;
                }),
            ),
          );
          return policyStream.pipe(
            Stream.switchMap(([myGen, includeRemote]) => {
              const reuseRoster = !usedInitialRoster ? initialRoster : undefined;
              usedInitialRoster = true;
              return subscribeGoat2ShellOnce(
                wire,
                input,
                { ...options, includeRemote },
                reuseRoster,
                myGen > 0,
              ).pipe(
                Stream.ensuring(
                  Effect.sync(() => {
                    if (reuseRoster !== undefined) {
                      releaseInitialRoster(reuseRoster);
                    }
                    if (myGen === generation && policyQueue !== null) {
                      Queue.endUnsafe(policyQueue);
                    }
                  }),
                ),
              );
            }),
          );
        }),
      ),
    );
  }
  return subscribeGoat2ShellOnce(wire, input, { ...options, includeRemote: options?.includeRemote ?? false });
}

function subscribeGoat2ShellOnce(
  wire: Wire,
  input: OrchestrationV2SubscribeShellInput,
  options?: Omit<SubscribeGoat2ShellOptions, "includeRemote"> & { readonly includeRemote?: boolean },
  preclaimedRoster?: ReturnType<ReturnType<typeof goat2HubRoster>["open"]>,
  forceFullResync = false,
): Stream.Stream<OrchestrationV2ShellStreamItem, unknown> {
  // Claim on subscription, before Stream.callback forks its producer or loads persistence.
  const claim = preclaimedRoster !== undefined
    ? Effect.succeed(preclaimedRoster)
    : Effect.acquireRelease(
        Effect.sync(() => {
          beginGoat2BotsSync(wire);
          return goat2HubRoster(wire).open();
        }),
        ({ answer }) => Effect.sync(() => {
          answer.close();
          endGoat2BotsSync(wire);
        }),
      );
  return Stream.unwrap(Effect.map(claim, roster => Stream.callback<OrchestrationV2ShellStreamItem, unknown>(
    (queue) =>
      Effect.gen(function* () {
        const hello = yield* wire.hello;
        const envId = hello.environmentId;
        // A host that pages launched threads sends each launcher's newest few and counts the rest (card_page).
        const launchPages = hello.hello.capabilities.includes(GOAT2_LAUNCH_PAGES_CAPABILITY);
        const crossMachineLaunchPages =
          launchPages && hello.hello.capabilities.includes(GOAT2_CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY);
        const fleetThreadPages = hello.hello.capabilities.includes(GOAT2_FLEET_THREAD_PAGES_CAPABILITY);
        const owner = retiredOwners.get(envId);
        const retired = () => owner !== retiredOwners.get(envId);
        roster.answer.retired = retired;
        recordGoat2EnvironmentId(wire, envId);
        const cursorStore = options?.cursorStore ?? defaultShellCursorStore;
        const batchMs = Math.max(0, options?.cardUpdateBatchMs ?? CARD_UPDATE_BATCH_MS);
        const includeRemote = options?.includeRemote ?? false;
        let closed = false;
        // Fence a terminal read behind live changes already queued on this
        // shell. A separate Promise consumer can otherwise outrun mergeAll.
        const completions = yield* Queue.unbounded<Deferred.Deferred<void>>();
        const run = Effect.runPromiseWith(yield* Effect.context<never>());
        const drainLive = Effect.gen(function* () {
          const done = yield* Deferred.make<void>();
          yield* Queue.offer(completions, done);
          yield* Deferred.await(done);
        });
        const pages = yield* Effect.acquireRelease(
          Effect.sync(() => {
            return bindProjectPages(envId, wire, includeRemote, run, drainLive, batch => {
              if (closed) return;
              takeCards(batch, true);
              if (live) flushPendingCards();
            }, fleetThreadPages);
          }),
          binding =>
            Effect.sync(() => {
              closed = true;
              binding.close();
            }),
        );

        // push/1: the host coalesces live card frames (one cards_changed, then one cards_caught_up per window).
        const push = yield* enableGoat2Push(wire);
        const loadCursorHook = options?.loadCursor ?? defaultShellCursorPersistence?.loadCursor;
        const saveCursorHook = options?.saveCursor ?? defaultShellCursorPersistence?.saveCursor;
        const loadBaselineHook = options?.loadBaseline ?? defaultShellCursorPersistence?.loadBaseline;
        const saveBaselineHook = options?.saveBaseline ?? defaultShellCursorPersistence?.saveBaseline;

        if (retired()) return yield* Effect.interrupt;
        const saved = forceFullResync ? undefined : cursorStore.get(envId);
        const exactResume =
          !forceFullResync &&
          input.afterSequence !== undefined &&
          saved !== undefined &&
          saved.cursor !== null &&
          saved.lastSequence === input.afterSequence;
        // Any other subscribe resumes from the cards this process already holds (PERF-P0-08): the phone's
        // governor closes sockets cleanly (code 1000) and its shell state subscribes again without
        // afterSequence, and the persisted baseline is only a copy of this entry that the phone drops
        // past 512 KiB. The consumer still gets a full snapshot below; only the wire payload shrinks.
        const memoryResume = !forceFullResync && !exactResume && saved !== undefined && saved.cursor !== null;
        const resumingWire = exactResume || memoryResume;
        let candidateBaseline: Goat2ShellBaseline | undefined = forceFullResync ? undefined : options?.initialCards;
        // A null in-memory cursor invalidates the previous on-disk pair, even
        // while an asynchronous delete of that pair is still pending.
        if (forceFullResync || saved?.cursor === null) candidateBaseline = undefined;
        if (!forceFullResync && saved === undefined && candidateBaseline === undefined && loadBaselineHook !== undefined) {
          candidateBaseline = yield* Effect.tryPromise({
            try: async () => {
              const loaded = loadBaselineHook(envId);
              return (
                (isPromiseLike<Goat2ShellBaseline | null | undefined>(loaded)
                  ? await loaded
                  : loaded) ?? undefined
              );
            },
            catch: () => undefined,
          }).pipe(Effect.orElseSucceed(() => undefined));
        }
        let persistedCursor: CardCursor | null = null;
        if (!resumingWire && candidateBaseline !== undefined && loadCursorHook !== undefined) {
          persistedCursor = yield* Effect.tryPromise({
            try: async () => {
              const loaded = loadCursorHook(envId);
              return (isPromiseLike<CardCursor | null | undefined>(loaded) ? await loaded : loaded) ?? null;
            },
            catch: () => null,
          }).pipe(Effect.orElseSucceed(() => null));
        }
        const restoredBaseline =
          !resumingWire &&
          candidateBaseline !== undefined &&
          candidateBaseline.cursor !== null &&
          candidateBaseline.cursor !== undefined &&
          (persistedCursor === null || valuesEqual(persistedCursor, candidateBaseline.cursor))
            ? candidateBaseline
            : undefined;
        // NEVER send a persisted cursor on cold start without a matching baseline card set:
        // a real host replays only deltas after `after`, which would wipe prior cards.
        const subscribeAfter: CardCursor | null =
          resumingWire && saved !== undefined
            ? saved.cursor
            : restoredBaseline !== undefined
              ? restoredBaseline.cursor
              : null;

        const cards = new Map<string, ThreadCard>();
        const remoteCardsByNode = new Map<string, Map<string, ThreadCard>>();
        const activeChildCards = new Map<string, ThreadCard>();
        const trackCard = (key: string, card: ThreadCard) => {
          if (card.machine) {
            const { machine, ...localView } = card;
            let scoped = remoteCardsByNode.get(machine.nodeId);
            if (scoped === undefined) {
              scoped = new Map();
              remoteCardsByNode.set(machine.nodeId, scoped);
            }
            scoped.set(card.id, localView);
          }
          if (isActiveChildBackgroundCard(card)) activeChildCards.set(key, card);
          else activeChildCards.delete(key);
        };
        const untrackCard = (key: string, previous: ThreadCard | undefined) => {
          activeChildCards.delete(key);
          if (previous?.machine) {
            const scoped = remoteCardsByNode.get(previous.machine.nodeId);
            if (scoped !== undefined) {
              scoped.delete(previous.id);
              if (scoped.size === 0) remoteCardsByNode.delete(previous.machine.nodeId);
            }
          }
        };
        if (resumingWire && saved !== undefined) {
          for (const [key, savedCard] of saved.cards) {
            if (!includeRemote && savedCard.machine) continue;
            cards.set(key, savedCard);
            trackCard(key, savedCard);
            recordGoat2ThreadCard(wire, savedCard);
            if (!savedCard.machine) recordGoat2ThreadCardMeta(wire, {
              threadId: savedCard.id, appliedSeq: savedCard.appliedSeq, cwd: savedCard.engine.cwd,
              projectId: savedCard.projectId, providerInstanceId: savedCard.engine.providerInstanceId, followUpMode: savedCard.followUpMode,
            });
            rememberRemoteMachine(wire, savedCard.machine);
          }
        } else if (restoredBaseline !== undefined) {
          const restoredEntries = Array.isArray(restoredBaseline.cards)
            ? restoredBaseline.cards
            : (restoredBaseline.cards as ReadonlyMap<string, ThreadCard>).values();
          for (const restoredCard of restoredEntries) {
            if (!includeRemote && restoredCard.machine) continue;
            const restoredKey = cardStoreKey(restoredCard.id, restoredCard.machine);
            cards.set(restoredKey, restoredCard);
            trackCard(restoredKey, restoredCard);
            rememberRemoteMachine(wire, restoredCard.machine);
            recordGoat2ThreadCard(wire, restoredCard);
            if (!restoredCard.machine) {
              recordGoat2ThreadCardMeta(wire, {
                threadId: restoredCard.id,
                appliedSeq: restoredCard.appliedSeq,
                cwd: restoredCard.engine.cwd,
                projectId: restoredCard.projectId,
                providerInstanceId: restoredCard.engine.providerInstanceId,
                followUpMode: restoredCard.followUpMode,
                ...(restoredCard.openAsks !== undefined ? { openAsks: restoredCard.openAsks } : {}),
              });
            }
          }
        }
        const shells = new Map<string, OrchestrationV2ThreadShell>();
        const folders = new Map<string, Map<string, ThreadCard>>();
        const cardFolder = new Map<string, string>();
        const folderShells = new Map<string, OrchestrationProjectShell>();
        let realProjects: Map<string, OrchestrationProjectShell> = new Map(
          resumingWire && saved !== undefined
            ? saved.realProjects
            : restoredBaseline?.realProjects !== undefined
              ? Array.isArray(restoredBaseline.realProjects)
                ? restoredBaseline.realProjects.map((project) => [project.id, project] as const)
                : (restoredBaseline.realProjects as ReadonlyMap<string, OrchestrationProjectShell>)
              : undefined,
        );
        const baselineRealProjects = new Map(realProjects);
        let inbox: Array<DecisionItem> =
          resumingWire && saved !== undefined
            ? [...saved.inbox]
            : restoredBaseline?.inbox !== undefined
              ? [...restoredBaseline.inbox]
              : [];
        const buildInboxIndex = (items: readonly DecisionItem[]) => {
          const localByThreadId = indexOpenInboxByThreadId(items);
          const byNode = new Map<string, Array<DecisionItem>>();
          const byNodeThreadId = new Map<string, Map<string, DecisionItem>>();
          for (const item of items) {
            if (!item.machine) continue;
            const { machine, ...local } = item;
            let scoped = byNode.get(machine.nodeId);
            if (scoped === undefined) byNode.set(machine.nodeId, (scoped = []));
            scoped.push(local);
            if (local.status === "open" && local.dock?.threadId && local.dock?.requestId) {
              let byThread = byNodeThreadId.get(machine.nodeId);
              if (byThread === undefined) byNodeThreadId.set(machine.nodeId, (byThread = new Map()));
              if (!byThread.has(local.dock.threadId)) byThread.set(local.dock.threadId, local);
            }
          }
          return { localByThreadId, byNode, byNodeThreadId };
        };
        let inboxIndex = buildInboxIndex(inbox);
        let docks = dockOf(inbox, includeRemote);
        let inboxPartial: InboxPartial | null = null;
        let lastCursor: CardCursor | null = subscribeAfter;
        let lastPersistedCursor: CardCursor | null | undefined = undefined;
        let readyProjects = false;
        let readyInbox = false;
        let caughtUp = false;
        let live = false;
        let timedOut = false;
        let wasReset = false;
        let sequence = exactResume && saved !== undefined ? saved.lastSequence : 0;
        const catchupDirtyCards = new Set<string>();
        const dirtyCardIds = new Set<string>();
        // Where a launcher lives depends only on which cards are held (launcherOwner.ts): one index, kept current as cards
        // arrive and leave, so a burst of card changes does not index every card again for each one.
        let launcherIndex: LauncherOwnerIndex | null = null;
        const launcherOwners = () =>
          (launcherIndex ??= makeLauncherOwnerIndex(cards.values(), { hostNodeId: wire.hostNodeId, environmentId: envId }));
        // The per-flush index of remote machines, over the incremental launcher/remote-card/inbox indexes.
        const machineScopeNow = () =>
          makeRemoteMachineScope(
            cards,
            inbox,
            { hostNodeId: wire.hostNodeId, environmentId: envId },
            launcherOwners(),
            remoteCardsByNode,
            inboxIndex.byNode,
            inboxIndex.byNodeThreadId,
          );
        // The copies last saved to the cursor store, each reused until its source changes: the host sends caught_up
        // ~50 ms after every change, and copying every card for each save cost O(cards) per frame. `cardsRevision`
        // counts every change of `cards`; `realProjects` and `inbox` are replaced whole, never changed in place.
        let cardsRevision = 0;
        let savedCards: { readonly revision: number; readonly copy: Map<string, ThreadCard> } | null = null;
        let savedProjects: { readonly source: unknown; readonly copy: Map<string, OrchestrationProjectShell> } | null = null;
        let savedInbox: { readonly source: unknown; readonly copy: Array<DecisionItem> } | null = null;
        // Cards that arrive or leave can move remote cards to another launcher row (their launcher's machine may come
        // from where its thread is held: a host names it by its Pen 2 id; a machine back after a reset): those cards
        // and every row they were or are now under project again (launcherOwner.ts launcherChange).
        const dirtyLauncherChange = (changed: ReadonlyArray<ThreadCard>, dirty: Set<string>) => {
          const moved = launcherChange(cards.values(), changed);
          for (const child of moved.children) dirty.add(cardStoreKey(child.id, child.machine));
          for (const parent of moved.parents) {
            dirty.add(parent.nodeId === null ? parent.threadId : cardStoreKey(parent.threadId, { nodeId: parent.nodeId, name: parent.nodeId }));
          }
        };
        let cardFlushTimer: ReturnType<typeof setTimeout> | null = null;

        const next = () => ++sequence;
        const emit = (items: ReadonlyArray<OrchestrationV2ShellStreamItem>) => {
          if (closed) return;
          for (const item of items) Queue.offerUnsafe(queue, item);
        };
        const resumableCursor = () => pages.partial ? null : lastCursor;
        const writePersistedCursor = () => {
          if (retired()) return;
          if (!pages.current) return;
          const cursor = resumableCursor();
          if (lastPersistedCursor !== undefined && valuesEqual(lastPersistedCursor, cursor)) return;
          lastPersistedCursor = cursor;
          if (saveCursorHook !== undefined) {
            try {
              const result = saveCursorHook(envId, cursor);
              if (isPromiseLike<void>(result)) {
                void Promise.resolve(result).catch(() => undefined);
              }
            } catch {
              // Best-effort persistence: never fail the live shell stream.
            }
          }
          if (saveBaselineHook !== undefined) {
            try {
              // Intentionally omit realProjects: OrchestrationProjectShell carries DateTime.Utc
              // values and subscribe_projects always replays the full project list.
              const baseline: Goat2ShellBaseline | null =
                cursor !== null
                  ? { cursor, cards: [...cards.values()], inbox: [...inbox] }
                  : null;
              const result = saveBaselineHook(envId, baseline);
              if (isPromiseLike<void>(result)) {
                void Promise.resolve(result).catch(() => undefined);
              }
            } catch {
              // Best-effort persistence: never fail the live shell stream.
            }
          }
        };
        // The baseline holds every card: write it at once, then at most every 2 s while the cursor keeps moving
        // (a 25-machine fleet moves it several times a second). The pair written is always this entry's cursor and
        // cards, so a cold start resumes from an older cursor at worst.
        const persistThrottle = makePersistThrottle(writePersistedCursor, SHELL_BASELINE_PERSIST_EVERY_MS);
        const persistCursorIfChanged = () => {
          if (saveCursorHook === undefined && saveBaselineHook === undefined) return;
          if (lastPersistedCursor !== undefined && valuesEqual(lastPersistedCursor, resumableCursor())) return;
          if (pages.partial) writePersistedCursor();
          else persistThrottle.request();
        };
        const saveCursorStore = () => {
          if (retired()) return;
          if (!pages.current) return;
          // The entry is where an afterSequence resume starts, so it never holds cards or a cursor the consumer has not
          // been sent: a live batch still waiting for its timer goes out first (flushPendingCards saves after it).
          if (live && !closed && dirtyCardIds.size > 0) {
            flushPendingCards();
            return;
          }
          if (savedCards === null || savedCards.revision !== cardsRevision) {
            savedCards = { revision: cardsRevision, copy: new Map(cards) };
          }
          if (savedProjects === null || savedProjects.source !== realProjects) {
            savedProjects = { source: realProjects, copy: new Map(realProjects) };
          }
          if (savedInbox === null || savedInbox.source !== inbox) savedInbox = { source: inbox, copy: [...inbox] };
          cursorStore.set(envId, {
            cursor: resumableCursor(),
            cards: savedCards.copy,
            realProjects: savedProjects.copy,
            inbox: savedInbox.copy,
            lastSequence: sequence,
          });
          persistCursorIfChanged();
        };
        const cancelCardFlush = () => {
          if (cardFlushTimer !== null) {
            clearTimeout(cardFlushTimer);
            cardFlushTimer = null;
          }
          dirtyCardIds.clear();
        };

        const joinFolder = (key: string, card: ThreadCard): string | null => {
          const id = remoteFolderProjectIdOf(card, realProjects.values());
          if (id) {
            const group = folders.get(id) ?? new Map<string, ThreadCard>();
            group.set(key, card);
            folders.set(id, group);
          }
          return id;
        };
        const removeFromFolder = (key: string): string | null => {
          const id = cardFolder.get(key);
          if (id === undefined) return null;
          cardFolder.delete(key);
          const group = folders.get(id);
          group?.delete(key);
          if (group !== undefined && group.size === 0) folders.delete(id);
          return id;
        };
        const refreshFolder = (id: string | null, out: Array<OrchestrationV2ShellStreamItem>, shouldEmit: boolean) => {
          if (!id) return;
          const group = folders.get(id);
          const shell = group ? folderProjectShell(id, group.values()) : null;
          const before = folderShells.get(id);
          if (shell) {
            folderShells.set(id, shell);
            if (shouldEmit && !projectShellEquals(before, shell)) {
              out.push({ kind: "project.updated", sequence: next(), project: shell });
            }
          } else if (before) {
            folderShells.delete(id);
            if (shouldEmit) {
              out.push({ kind: "project.removed", sequence: next(), projectId: before.id });
            }
          }
        };
        // The archive is v1's own bounded query (state/shellReducer.ts:161-177): the live shell only holds active rows,
        // and an archived card leaves it as a removal.
        const reproject = (
          key: string,
          out: Array<OrchestrationV2ShellStreamItem>,
          shouldEmit: boolean,
          computed?: OrchestrationV2ThreadShell | null,
          localActiveChildren?: ReturnType<typeof indexActiveBackgroundChildren>,
          machineScope?: RemoteMachineScope,
        ) => {
          const card = cards.get(key);
          const before = shells.get(key);
          const shell =
            computed !== undefined
              ? computed
              : card
                ? projectCard(card, cards, inbox, envId, wire.hostNodeId, localActiveChildren, machineScope, realProjects.values(), inboxIndex.localByThreadId)
                : null;
          if (shell) shells.set(key, shell);
          else shells.delete(key);
          if (!shouldEmit) return;
          const visible = shell !== null && shell.archivedAt === null;
          const wasVisible = before !== undefined && before.archivedAt === null;
          if (wasVisible && !visible) {
            out.push({ kind: "thread.removed", sequence: next(), location: "active", threadId: before.id });
          }
          if (visible) {
            out.push({ kind: "thread.updated", sequence: next(), location: "active", thread: shell });
          }
        };
        const snapshot = (): OrchestrationV2ShellStreamItem => {
          const threads = [...shells.values()];
          return {
            kind: "snapshot",
            snapshot: {
              schemaVersion: 2,
              snapshotSequence: next(),
              projects: [
                ...realProjects.values(),
                ...[...folderShells.values()].sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0)),
              ],
              threads: threads.filter((t) => t.archivedAt === null),
              archivedThreads: [],
            },
          };
        };
        // Only cards that project join a folder, so one bad card never takes its folder (and its valid peers) down.
        const rebuild = () => {
          shells.clear();
          folders.clear();
          cardFolder.clear();
          folderShells.clear();
          const machineScope = machineScopeNow();
          const localActiveChildren = indexActiveBackgroundChildren(activeChildCards.values(), wire.hostNodeId, machineScope.launchers, envId);
          for (const [key, card] of cards) {
            const shell = projectCard(card, cards, inbox, envId, wire.hostNodeId, localActiveChildren, machineScope, realProjects.values(), inboxIndex.localByThreadId);
            if (shell) {
              shells.set(key, shell);
              const folderId = joinFolder(key, card);
              if (folderId) cardFolder.set(key, folderId);
            }
          }
          for (const id of folders.keys()) refreshFolder(id, [], false);
        };

        const flushCardIds = (
          ids: ReadonlySet<string>,
          out: Array<OrchestrationV2ShellStreamItem>,
          shouldEmit: boolean,
        ) => {
          if (ids.size === 0) return;
          const machineScope = machineScopeNow();
          const localActiveChildren = indexActiveBackgroundChildren(activeChildCards.values(), wire.hostNodeId, machineScope.launchers, envId);
          const touchedFolders = new Set<string>();
          const computedShells = new Map<string, OrchestrationV2ThreadShell | null>();
          for (const key of ids) {
            const oldFolder = removeFromFolder(key);
            if (oldFolder) touchedFolders.add(oldFolder);
            const card = cards.get(key);
            const shell = card
              ? projectCard(card, cards, inbox, envId, wire.hostNodeId, localActiveChildren, machineScope, realProjects.values(), inboxIndex.localByThreadId)
              : null;
            computedShells.set(key, shell);
            if (shell !== null && card !== undefined) {
              const newFolder = joinFolder(key, card);
              if (newFolder) {
                cardFolder.set(key, newFolder);
                touchedFolders.add(newFolder);
              }
            }
          }
          // New/updated folder projects go out before the threads that name them.
          for (const folderId of touchedFolders) {
            if (folders.has(folderId)) refreshFolder(folderId, out, shouldEmit);
          }
          for (const key of ids) {
            reproject(key, out, shouldEmit, computedShells.get(key) ?? null);
          }
          for (const folderId of touchedFolders) {
            if (!folders.has(folderId)) refreshFolder(folderId, out, shouldEmit);
          }
        };

        const flushPendingCards = () => {
          if (cardFlushTimer !== null) {
            clearTimeout(cardFlushTimer);
            cardFlushTimer = null;
          }
          if (closed || !live || dirtyCardIds.size === 0) {
            dirtyCardIds.clear();
            return;
          }
          const ids = new Set(dirtyCardIds);
          dirtyCardIds.clear();
          const out: Array<OrchestrationV2ShellStreamItem> = [];
          flushCardIds(ids, out, true);
          emit(out);
          saveCursorStore();
        };

        const scheduleCardFlush = () => {
          if (cardFlushTimer !== null || closed) return;
          cardFlushTimer = setTimeout(() => {
            cardFlushTimer = null;
            flushPendingCards();
          }, batchMs);
        };

        if (resumingWire || restoredBaseline !== undefined) {
          rebuild();
        }

        if (subscribeAfter === null) clearGoat2ThreadCards(wire);
        yield* Effect.addFinalizer(() => Effect.sync(() => {
          closed = true;
          cancelCardFlush();
          persistThrottle.close();
        }));

        const optional = (source: "projects" | "inbox") =>
          wire
            .subscribe({ type: source === "projects" ? "subscribe_projects" : "subscribe_inbox" })
            .pipe(
              Stream.map((frame): Signal => ({ source, frame })),
              Stream.catch((error) =>
                error instanceof Goat2SubscriptionError
                  ? Stream.fromEffect(
                      Effect.logWarning("GOAT 2 " + source + " subscription refused: " + error.message).pipe(
                        Effect.as({
                          source: source === "projects" ? ("projects-refused" as const) : ("inbox-refused" as const),
                        }),
                      ),
                    )
                  : Stream.fail(error),
              ),
            );

        roster.answer.onReplace = () => {
          goat2HubRoster(wire).refreshed = true;
          clearGoat2Bots(wire);
        };
        roster.answer.resume = () => !closed && live && pages.current && !pages.partial && !retired() && lastCursor
          ? { after: lastCursor, includeRemote } : undefined;
        // Only after the catch-up of a saved cursor: never a full answer or anything after a reset.
        if (subscribeAfter !== null) {
          roster.answer.cardsResume = () => !closed && caughtUp && !wasReset && pages.current &&
            !pages.partial && !retired() && lastCursor ? { after: lastCursor, includeRemote } : undefined;
        }
        const signals = Stream.mergeAll(
          [
            wire
              .subscribe({
                type: "subscribe_cards", after: subscribeAfter, includeRemote,
                ...(subscribeAfter === null ? {
                  projectPage: {
                    kind: "initial" as const,
                    sort: "settled",
                    ...(launchPages ? { launchChildren: true } : {}),
                    ...(crossMachineLaunchPages ? { crossMachineLaunchChildren: true } : {}),
                  },
                } : {}),
              }, roster.cards, roster.answer)
              .pipe(Stream.map((frame): Signal => ({ source: "cards", frame }))),
            Stream.fromQueue(completions).pipe(Stream.map((done): Signal => ({ source: "page-end", done }))),
            optional("projects"),
            optional("inbox"),
            Stream.fromEffect(Effect.sleep("3 seconds").pipe(Effect.as({ source: "timeout" as const }))),
          ],
          { concurrency: "unbounded" },
        );

        // One card or a batch of cards (card_changed / cards_changed): kept when not older than the held version.
        // Coalesces threadRegistry notifications once per parent across the entire batch so multi-child updates
        // never trigger N back-to-back synchronous parent projection rebuilds.
        const takeCards = (batch: ReadonlyArray<ThreadCard>, fromPage = false) => {
          const accepted: Array<ThreadCard> = [];
          let botTaskChanged = false;
          // One set for the whole batch: nothing in the loop changes which one applies.
          const dirty = live ? dirtyCardIds : exactResume && !wasReset ? catchupDirtyCards : null;
          // The cards this batch added, as now held (a later version in the same batch replaces the earlier one).
          const added = new Map<string, ThreadCard>();
          for (const card of batch) {
            if (!includeRemote && card.machine) continue;
            const key = cardStoreKey(card.id, card.machine);
            const previous = cards.get(key);
            if (isStaleCardUpdate(previous, card) || (fromPage && previous?.cardSeq === card.cardSeq)) continue;
            if (!fromPage) pages.changed(card.id, card.machine?.nodeId);
            cards.set(key, card);
            trackCard(key, card);
            cardsRevision += 1;
            rememberRemoteMachine(wire, card.machine);
            accepted.push(card);
            if (!card.machine) {
              recordGoat2ThreadCardMeta(wire, {
                threadId: card.id,
                appliedSeq: card.appliedSeq,
                cwd: card.engine.cwd,
                projectId: card.projectId,
                providerInstanceId: card.engine.providerInstanceId,
                followUpMode: card.followUpMode,
                ...(card.openAsks !== undefined ? { openAsks: card.openAsks } : {}),
              });
              if (card.botId !== null) botTaskChanged = true;
            }
            if (previous === undefined) {
              launcherIndex?.add(card);
              added.set(key, card);
            } else if (added.has(key)) {
              added.set(key, card);
            }
            if (dirty === null) continue;
            dirty.add(key);
            for (const pk of parentStoreKeysFor(card, launcherOwners())) dirty.add(pk);
          }
          // launcherChange walks every held card: once for the batch, where each added card used to walk them all.
          if (dirty !== null && added.size > 0) dirtyLauncherChange([...added.values()], dirty);
          if (accepted.length > 0) recordGoat2ThreadCards(wire, accepted);
          if (botTaskChanged) notifyGoat2BotTaskChange(wire);
        };

        const handleSignal = (signal: Signal) =>
          Effect.sync(() => {
            if (closed) return;
            const out: Array<OrchestrationV2ShellStreamItem> = [];

            if (signal.source === "page-end") {
              Deferred.doneUnsafe(signal.done, Effect.void);
              return;
            }
            if (signal.source === "timeout") {
              timedOut = true;
            } else if (signal.source === "projects-refused") {
              readyProjects = true;
            } else if (signal.source === "inbox-refused") {
              readyInbox = true;
            } else if (signal.source === "projects") {
              if (signal.frame.type !== "projects") return;
              if (live) flushPendingCards();
              const nextProjects = new Map<string, OrchestrationProjectShell>(
                realProjectShells(signal.frame.projects as Array<Project>).map((p) => [p.id, p]),
              );
              for (const [id] of realProjects) {
                if (!nextProjects.has(id)) removeGoat2ProjectRoot(wire, id);
              }
              for (const [id, p] of nextProjects) {
                recordGoat2ProjectRoot(wire, id, p.workspaceRoot);
              }
              if (live) {
                for (const [id, p] of realProjects) {
                  if (!nextProjects.has(id)) out.push({ kind: "project.removed", sequence: next(), projectId: p.id });
                }
                for (const [id, p] of nextProjects) {
                  if (!projectShellEquals(realProjects.get(id), p)) {
                    out.push({ kind: "project.updated", sequence: next(), project: p });
                  }
                }
              }
              // A project-less card shows under the host project that holds its checkout (folderPlacement.ts), so a
              // project added, moved or removed re-places those cards.
              const rootsChanged = projectRootsKey(realProjects) !== projectRootsKey(nextProjects);
              realProjects = nextProjects;
              readyProjects = true;
              if (live) {
                if (rootsChanged) {
                  const unplaced = new Set<string>();
                  for (const [key, card] of cards) if (!card.machine && card.projectId === null) unplaced.add(key);
                  flushCardIds(unplaced, out, true);
                }
                emit(out);
                saveCursorStore();
                return;
              }
            } else if (signal.source === "inbox") {
              if (signal.frame.type !== "inbox") return;
              // The web client's split-snapshot rules (@goat2/client inboxSnapshot.ts): a list shows only once whole.
              const step = foldInboxSnapshot(inboxPartial, signal.frame);
              if (step.kind === "partial") {
                inboxPartial = step.partial;
                return;
              }
              inboxPartial = null;
              readyInbox = true;
              // A malformed list counts as a refused feed: the shell keeps the list it has.
              if (step.kind === "complete") {
                const nextInbox = [...step.items];
                const nextDocks = dockOf(nextInbox, includeRemote);
                const touched = new Set<string>();
                for (const [key, request] of nextDocks) if (docks.get(key) !== request) touched.add(key);
                for (const key of docks.keys()) if (!nextDocks.has(key)) touched.add(key);
                // No card's request changed (most lists: another machine's item, a status that docks nothing): no
                // card projects again, so the pending batch keeps its timer and no per-flush index is built.
                if (live && touched.size > 0) flushPendingCards();
                inbox = nextInbox;
                inboxIndex = buildInboxIndex(nextInbox);
                docks = nextDocks;
                if (live) {
                  if (touched.size === 0) {
                    // A pending batch saves the entry with this list when it flushes; saving now would flush it early.
                    if (dirtyCardIds.size === 0) saveCursorStore();
                    return;
                  }
                  const machineScope = machineScopeNow();
                  const localActiveChildren = indexActiveBackgroundChildren(activeChildCards.values(), wire.hostNodeId, machineScope.launchers, envId);
                  for (const key of touched) {
                    if (cards.has(key)) reproject(key, out, true, undefined, localActiveChildren, machineScope);
                  }
                  emit(out);
                  saveCursorStore();
                  return;
                }
                if (exactResume && !wasReset) {
                  for (const key of touched) if (cards.has(key)) catchupDirtyCards.add(key);
                }
              }
            } else if ("frame" in signal) {
              const f = signal.frame;
              if (f.type === "card_page") {
                if (includeRemote || !f.nodeId) {
                  const wasPartial = pages.partial;
                  pages.receive(f);
                  // A drop before caught_up must invalidate memory as well as
                  // disk, without flushing the live batch early.
                  if (!wasPartial && pages.partial) {
                    const prior = cursorStore.get(envId);
                    if (prior && !retired()) cursorStore.set(envId, { ...prior, cursor: null });
                    persistCursorIfChanged();
                  }
                }
                return;
              }
              if (f.type === "cards_reset") {
                if (includeRemote || !f.machine) pages.reset(f.machine?.nodeId);
                if (f.machine) {
                  if (!includeRemote) return;
                  const resetNodeId = f.machine.nodeId;
                  const removedKeys = new Set<string>();
                  const removedCards: Array<ThreadCard> = [];
                  const removedParents = new Set<string>();
                  const dirty = live ? dirtyCardIds : exactResume && !wasReset ? catchupDirtyCards : null;
                  for (const [key, existing] of cards) {
                    if (existing.machine?.nodeId === resetNodeId) {
                      removedKeys.add(key);
                      removedCards.push(existing);
                    }
                  }
                  if (dirty !== null && removedCards.length > 0) {
                    const owners = launcherOwners();
                    for (const existing of removedCards) {
                      for (const pk of parentStoreKeysFor(existing, owners)) removedParents.add(pk);
                    }
                  }
                  for (const existing of removedCards) {
                    const key = cardStoreKey(existing.id, existing.machine);
                    cards.delete(key);
                    untrackCard(key, existing);
                    cardsRevision += 1;
                    removeGoat2ThreadCard(wire, existing.id, existing.machine);
                    launcherIndex?.remove(existing);
                  }
                  remoteCardsByNode.delete(resetNodeId);
                  lastCursor = removeRemoteFromCardCursor(lastCursor, resetNodeId);
                  if (removedKeys.size > 0 && dirty !== null) {
                    for (const key of removedKeys) dirty.add(key);
                    for (const pk of removedParents) dirty.add(pk);
                    dirtyLauncherChange(removedCards, dirty);
                    if (live) flushPendingCards();
                  }
                  saveCursorStore();
                  return;
                }
                cancelCardFlush();
                catchupDirtyCards.clear();
                cards.clear();
                remoteCardsByNode.clear();
                activeChildCards.clear();
                cardsRevision += 1;
                launcherIndex = null;
                shells.clear();
                folders.clear();
                cardFolder.clear();
                folderShells.clear();
                clearGoat2Bots(wire);
                clearGoat2ThreadCards(wire);
                lastCursor = null;
                caughtUp = false;
                live = false;
                wasReset = true;
                saveCursorStore();
                return;
              } else if (f.type === "bot_changed") {
                applyGoat2BotChanged(wire, f.bot);
                roster.answer.applied(f.bot);
                return;
              } else if (f.type === "bot_removed") {
                applyGoat2BotRemoved(wire, f.botId);
                return;
              } else if (f.type === "cards_caught_up") {
                pages.caughtUp();
                if (pages.current) {
                  const pager = projectCardPagerFor(envId);
                  pager.setCrossMachineLaunchSupport(pager.supported && crossMachineLaunchPages);
                }
                markGoat2BotsSnapshotReady(wire);
                roster.answer.caughtUp(f);
                const cursor = applyCardCursorCaughtUp(lastCursor, f.cursor, f.delta);
                if (live) {
                  lastCursor = cursor;
                  caughtUp = true;
                  if (push) {
                    // Under push/1 this caught_up ends one host batch: show it now (the flush saves this cursor).
                    if (dirtyCardIds.size > 0) flushPendingCards();
                    else saveCursorStore();
                    return;
                  }
                  // Live, the host sends caught_up ~50 ms after each change (ws LATER_CAUGHT_UP_EVERY). Flushing here
                  // cut every 250 ms batch short; the pending flush saves this cursor with the cards it emits, and a
                  // socket lost before it leaves the saved entry at the older cursor, which replays those cards.
                  if (cardFlushTimer === null && dirtyCardIds.size === 0) saveCursorStore();
                  return;
                }
                lastCursor = cursor;
                caughtUp = true;
              } else if (f.type === "card_changed" || f.type === "cards_changed") {
                // cards_changed (push/1): the newest version of each card in one host window, same rules per card.
                takeCards(f.type === "card_changed" ? [f.card] : f.cards);
                if (live) {
                  if (dirtyCardIds.size > 0) scheduleCardFlush();
                  return;
                }
              } else if (f.type === "card_removed") {
                if (!includeRemote && f.machine) return;
                pages.changed(f.threadId, f.machine?.nodeId);
                const key = cardStoreKey(f.threadId, f.machine);
                const previous = cards.get(key);
                if (!previous) return;
                cards.delete(key);
                untrackCard(key, previous);
                cardsRevision += 1;
                launcherIndex?.remove(previous);
                removeGoat2ThreadCard(wire, f.threadId, f.machine);
                if (!f.machine) removeGoat2ThreadMeta(wire, f.threadId);
                const dirty = live ? dirtyCardIds : exactResume && !wasReset ? catchupDirtyCards : null;
                if (dirty !== null) {
                  dirty.add(key);
                  for (const pk of parentStoreKeysFor(previous, launcherOwners())) dirty.add(pk);
                  dirtyLauncherChange([previous], dirty);
                }
                if (live) {
                  scheduleCardFlush();
                  return;
                }
              } else {
                return;
              }
            }

            if (!live && caughtUp && ((readyProjects && readyInbox) || timedOut)) {
              if (exactResume && !wasReset) {
                for (const [id, p] of baselineRealProjects) {
                  if (!realProjects.has(id)) out.push({ kind: "project.removed", sequence: next(), projectId: p.id });
                }
                for (const [id, p] of realProjects) {
                  if (!projectShellEquals(baselineRealProjects.get(id), p)) {
                    out.push({ kind: "project.updated", sequence: next(), project: p });
                  }
                }
                // Projects that changed while away re-place the project-less cards (folderPlacement.ts).
                if (projectRootsKey(baselineRealProjects) !== projectRootsKey(realProjects)) {
                  for (const [key, card] of cards) if (!card.machine && card.projectId === null) catchupDirtyCards.add(key);
                }
                flushCardIds(catchupDirtyCards, out, true);
                catchupDirtyCards.clear();
                live = true;
                out.push({ kind: "synchronized" });
              } else {
                catchupDirtyCards.clear();
                rebuild();
                live = true;
                out.push(snapshot(), { kind: "synchronized" });
              }
              emit(out);
              saveCursorStore();
            }
          });

        const consumed = Effect.sync(() => roster.answer.consumed());
        const applySignal = (signal: Signal) => signal.source === "cards" && roster.answer.unapplied > 0
          ? Effect.andThen(handleSignal(signal), consumed)
          : handleSignal(signal);
        yield* Stream.runForEach(signals, applySignal).pipe(
          Effect.onExit((exit) =>
            Effect.sync(() => {
              if (closed) return;
              if (Exit.isFailure(exit)) {
                cancelCardFlush();
                Queue.failCauseUnsafe(queue, exit.cause);
              } else {
                flushPendingCards();
                Queue.endUnsafe(queue);
              }
            }),
          ),
          Effect.forkScoped,
        );
      }),
    { bufferSize: Infinity },
  )));
}

export const registerGoat2Methods = () => ({
  "goat2.subscribeUsageLimitRecovery": (wire: Wire, input: unknown) =>
    subscribeGoat2UsageLimitRecovery(wire, input as { threadId: string }),
  "goat2.retryUsageLimit": (wire: Wire, input: unknown) => {
    const { threadId, runId } = input as { threadId: string; runId: string };
    return wire.command({ type: "retry_thread", ...wireThread(threadId, wire), expectedRunId: runId });
  },
  "goat2.dismissUsageLimit": (wire: Wire, input: unknown) => {
    const { threadId, requestId } = input as { threadId: string; requestId: string };
    return wire.command({ type: "resolve_request", ...wireThread(threadId, wire), requestId, outcome: "cancel" });
  },
  [ORCHESTRATION_V2_WS_METHODS.subscribeShell]: (wire: Wire, input: unknown) =>
    subscribeGoat2Shell(wire, input as OrchestrationV2SubscribeShellInput, { includeRemote: "policy" }),
  [ORCHESTRATION_V2_WS_METHODS.subscribeThread]: (wire: Wire, input: unknown) =>
    withProjectSelection(wire, (input as OrchestrationV2SubscribeThreadInput).threadId,
      subscribeGoat2Thread(wire, input as OrchestrationV2SubscribeThreadInput)),
  [ORCHESTRATION_V2_WS_METHODS.getThreadProjection]: (wire: Wire, input: unknown) =>
    getGoat2ThreadProjection(wire, input as OrchestrationV2GetThreadProjectionInput),
  [GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD]: (wire: Wire, input: unknown) =>
    loadEarlierGoat2ThreadHistory(wire, input as LoadEarlierGoat2ThreadHistoryInput),
  [ORCHESTRATION_V2_WS_METHODS.dispatchCommand]: (wire: Wire, input: unknown) =>
    dispatchGoat2Command(wire, input as OrchestrationV2Command),
  [ORCHESTRATION_V2_WS_METHODS.launchThread]: (wire: Wire, input: unknown) =>
    launchGoat2Thread(wire, input as OrchestrationV2ThreadLaunchInput),
  [ORCHESTRATION_V2_WS_METHODS.forkThread]: (wire: Wire, input: unknown) =>
    forkGoat2Thread(wire, input as OrchestrationV2ThreadForkInput),
  [ORCHESTRATION_V2_WS_METHODS.getTurnItem]: (wire: Wire, input: unknown) =>
    getGoat2TurnItem(wire, input as OrchestrationV2GetTurnItemInput),
  [ORCHESTRATION_V2_WS_METHODS.stopHeldTurn]: (wire: Wire, input: unknown) =>
    stopGoat2HeldTurn(wire, input as OrchestrationV2StopHeldTurnInput),
  [GOAT2_GOAL_CONTROL_METHOD]: (wire: Wire, input: unknown) =>
    controlGoat2Goal(wire, input as Goat2GoalControlInput),
  [GOAT2_PERSISTENCE_CONTROL_METHOD]: controlGoat2Persistence,
  ...registerGoat2DecisionMethods(),
});
