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
  type OrchestrationV2SubscribeShellInput,
  type OrchestrationV2SubscribeThreadInput,
  type OrchestrationV2ThreadForkInput,
  type OrchestrationV2ThreadLaunchInput,
  type OrchestrationV2ThreadShell,
} from "@goat/contracts";
import type { CardCursor, DecisionItem, MachineRef, Project, ThreadCard } from "@goat2/contracts-rs";
import { Cause, DateTime, Effect, Exit, Queue, Stream } from "effect";
import {
  applyGoat2BotChanged,
  applyGoat2BotRemoved,
  beginGoat2BotsSync,
  clearGoat2Bots,
  endGoat2BotsSync,
  markGoat2BotsSnapshotReady,
  notifyGoat2BotTaskChange,
} from "./botMethods.ts";
import { dispatchGoat2Command, forkGoat2Thread, getGoat2TurnItem, launchGoat2Thread } from "./commandMethod.ts";
import { registerGoat2DecisionMethods } from "./decisionMethod.ts";
import type { HostFrame } from "./frames.ts";
import { encodeRemoteMachineThreadId, rememberRemoteMachine, REMOTE_MACHINE_ID_PREFIX } from "./remoteThreadIdentity.ts";
import {
  folderProjectIdOf,
  folderProjectShell,
  indexActiveBackgroundChildren,
  projectThreadShell,
  realProjectShells,
  type Goat2ThreadVisitAck,
} from "./shellProjection.ts";
import {
  getGoat2ThreadProjection,
  GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD,
  loadEarlierGoat2ThreadHistory,
  subscribeGoat2Thread,
  type LoadEarlierGoat2ThreadHistoryInput,
} from "./threadMethod.ts";
import {
  clearGoat2ThreadCards,
  getGoat2ThreadVisit,
  onGoat2ThreadVisitChange,
  recordGoat2ProjectRoot,
  recordGoat2ThreadCard,
  recordGoat2ThreadCardMeta,
  removeGoat2ProjectRoot,
  removeGoat2ThreadCard,
  removeGoat2ThreadMeta,
} from "./threadRegistry.ts";
import { Goat2SubscriptionError, Goat2WireClosedError, type makeGoat2Wire } from "./wire.ts";

export const CARD_UPDATE_BATCH_MS = 250;

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type Signal =
  | { source: "cards" | "projects" | "inbox"; frame: HostFrame }
  | { source: "projects-refused" | "inbox-refused" | "timeout" }
  | { source: "visit"; cardKey: string };

export interface Goat2ShellCursorEntry {
  cursor: CardCursor | null;
  cards: Map<string, ThreadCard>;
  realProjects: Map<string, OrchestrationProjectShell>;
  inbox: Array<DecisionItem>;
  lastSequence: number;
  disconnectedUnexpectedly: boolean;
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

export interface SubscribeGoat2ShellOptions {
  readonly cursorStore?: Goat2ShellCursorStore;
  readonly cardUpdateBatchMs?: number;
  readonly includeRemote?: boolean;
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
let defaultShellCursorPersistence: Goat2ShellCursorPersistence | null = null;

export function setDefaultGoat2ShellCursorPersistence(
  persistence: Goat2ShellCursorPersistence | null,
): void {
  defaultShellCursorPersistence = persistence;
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

const remoteFolderProjectIdOf = (card: ThreadCard): string | null => {
  if (!card.machine) return folderProjectIdOf(card);
  return card.projectId === null
    ? `goat2-folder:remote:${encodeURIComponent(card.machine.nodeId)}:${card.engine.cwd || ""}`
    : null;
};

const cardStoreKey = (threadId: string, machine?: MachineRef | null): string =>
  machine ? `${machine.nodeId}\0${threadId}` : threadId;

const mapRemoteLaunchedBy = (
  launchedBy: OrchestrationV2ThreadShell["launchedBy"],
  machine: MachineRef,
  envId: string,
  hostNodeId: string | undefined,
): OrchestrationV2ThreadShell["launchedBy"] => {
  if (launchedBy === undefined) return undefined;
  const launcherNode = launchedBy.environmentId?.trim() || null;
  const environmentId = EnvironmentId.make(envId);
  if (launcherNode === null) {
    return {
      ...launchedBy,
      environmentId,
      threadId: ThreadId.make(encodeRemoteMachineThreadId(machine.nodeId, launchedBy.threadId)),
    };
  }
  const isLocalHost =
    launcherNode === envId || (hostNodeId !== undefined && launcherNode === hostNodeId);
  return {
    ...launchedBy,
    environmentId,
    threadId: isLocalHost
      ? launchedBy.threadId
      : ThreadId.make(encodeRemoteMachineThreadId(launcherNode, launchedBy.threadId)),
  };
};

const projectCard = (
  card: ThreadCard,
  byKey: ReadonlyMap<string, ThreadCard>,
  inbox: readonly DecisionItem[],
  envId: string,
  hostNodeId: string | undefined,
  localActiveChildren?: ReturnType<typeof indexActiveBackgroundChildren>,
  visitAck?: Goat2ThreadVisitAck,
): OrchestrationV2ThreadShell | null => {
  if (!card.machine) return projectThreadShell(card, byKey, inbox, localActiveChildren, visitAck);
  const { machine, ...localView } = card;
  const scopedById = new Map<string, ThreadCard>();
  for (const candidate of byKey.values()) {
    if (candidate.machine?.nodeId === machine.nodeId) {
      const { machine: _candidateMachine, ...candidateLocal } = candidate;
      scopedById.set(candidate.id, candidateLocal);
    }
  }
  const scopedInbox: Array<DecisionItem> = [];
  for (const item of inbox) {
    if (item.machine?.nodeId === machine.nodeId) {
      const { machine: _itemMachine, ...itemLocal } = item;
      scopedInbox.push(itemLocal);
    }
  }
  const projected = projectThreadShell(localView, scopedById, scopedInbox, undefined, visitAck);
  if (projected === null) return null;
  const scopedThreadId = ThreadId.make(encodeRemoteMachineThreadId(machine.nodeId, projected.id));
  const remoteFolderId = remoteFolderProjectIdOf(card);
  const scopedProjectId = ProjectId.make(
    remoteFolderId ?? `${REMOTE_MACHINE_ID_PREFIX}${encodeURIComponent(machine.nodeId)}:${projected.projectId}`,
  );
  const launchedBy = mapRemoteLaunchedBy(projected.launchedBy, machine, envId, hostNodeId);
  return {
    ...projected,
    remoteMachine: machine,
    ...(launchedBy !== undefined ? { launchedBy } : {}),
    ...(card.openAsks !== undefined ? { remoteOpenAsks: card.openAsks } : {}),
    // needsYou names only the newest request; openAsks also finds older requests.
    // Peers predating openAsks expose only the newest request kind.
    ...(!card.fenced && ((card.openAsks ?? 0) > 0 || (card.openAsks === undefined &&
      (card.needsYou?.kind === "approval" || card.needsYou?.kind === "question" || card.needsYou?.kind === "decision")))
      ? { remoteNeedsYou: true }
      : {}),
    id: scopedThreadId,
    projectId: scopedProjectId,
    pendingBackgroundTasks: (projected.pendingBackgroundTasks ?? []).map((task) =>
      task.kind === "subagent" && task.childThreadId !== undefined
        ? {
            ...task,
            childThreadId: ThreadId.make(
              encodeRemoteMachineThreadId(machine.nodeId, task.childThreadId),
            ),
          }
        : task,
    ),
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

function valuesEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
  if (DateTime.isDateTime(a) && DateTime.isDateTime(b)) {
    return DateTime.toEpochMillis(a) === DateTime.toEpochMillis(b);
  }
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!valuesEqual(a[i], b[i])) return false;
    }
    return true;
  }
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) return false;
  for (const key of leftKeys) {
    if (!Object.prototype.hasOwnProperty.call(right, key)) return false;
    if (!valuesEqual(left[key], right[key])) return false;
  }
  return true;
}

function projectShellEquals(
  a: OrchestrationProjectShell | undefined,
  b: OrchestrationProjectShell | undefined,
): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined) return false;
  return (
    a.id === b.id &&
    a.title === b.title &&
    a.hasCustomTitle === b.hasCustomTitle &&
    a.workspaceRoot === b.workspaceRoot &&
    a.defaultThreadEnvMode === b.defaultThreadEnvMode &&
    a.autoPull === b.autoPull &&
    a.faviconPath === b.faviconPath &&
    valuesEqual(a.createdAt, b.createdAt) &&
    valuesEqual(a.updatedAt, b.updatedAt) &&
    valuesEqual(a.pinnedAt, b.pinnedAt) &&
    valuesEqual(a.archivedAt, b.archivedAt) &&
    valuesEqual(a.defaultModelSelection, b.defaultModelSelection) &&
    valuesEqual(a.repositoryIdentity, b.repositoryIdentity) &&
    valuesEqual(a.projectIcon, b.projectIcon) &&
    valuesEqual(a.scripts, b.scripts)
  );
}

const isPromiseLike = <T>(value: unknown): value is PromiseLike<T> =>
  value !== null && (typeof value === "object" || typeof value === "function") && "then" in value && typeof (value as { then?: unknown }).then === "function";

/**
 * v1 subscribeShell over GOAT 2 cards.
 *
 * Supports cursor-resuming reconnects (both exact `afterSequence` resume and unexpected transport drop
 * resume), folder-before-thread ordering, and 250ms live card update coalescing (<= 4 UI updates/sec).
 */
export function subscribeGoat2Shell(
  wire: Wire,
  input: OrchestrationV2SubscribeShellInput,
  options?: SubscribeGoat2ShellOptions,
): Stream.Stream<OrchestrationV2ShellStreamItem, unknown> {
  return Stream.callback<OrchestrationV2ShellStreamItem, unknown>(
    (queue) =>
      Effect.gen(function* () {
        const hello = yield* wire.hello;
        const envId = hello.environmentId;
        const cursorStore = options?.cursorStore ?? defaultShellCursorStore;
        const batchMs = Math.max(0, options?.cardUpdateBatchMs ?? CARD_UPDATE_BATCH_MS);
        const includeRemote = options?.includeRemote ?? false;
        const loadCursorHook = options?.loadCursor ?? defaultShellCursorPersistence?.loadCursor;
        const saveCursorHook = options?.saveCursor ?? defaultShellCursorPersistence?.saveCursor;
        const loadBaselineHook = options?.loadBaseline ?? defaultShellCursorPersistence?.loadBaseline;
        const saveBaselineHook = options?.saveBaseline ?? defaultShellCursorPersistence?.saveBaseline;

        const saved = cursorStore.get(envId);
        const exactResume =
          input.afterSequence !== undefined &&
          saved !== undefined &&
          saved.cursor !== null &&
          saved.lastSequence === input.afterSequence;
        const transportReconnectResume =
          input.afterSequence === undefined &&
          saved !== undefined &&
          saved.disconnectedUnexpectedly &&
          saved.cursor !== null;
        const resumingWire = exactResume || transportReconnectResume;
        if (transportReconnectResume && saved !== undefined) {
          saved.disconnectedUnexpectedly = false;
        }
        let candidateBaseline: Goat2ShellBaseline | undefined = options?.initialCards;
        if (!resumingWire && candidateBaseline === undefined && loadBaselineHook !== undefined) {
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
        if (resumingWire && saved !== undefined) {
          for (const [key, savedCard] of saved.cards) {
            if (!includeRemote && savedCard.machine) continue;
            cards.set(key, savedCard);
            if (!savedCard.machine) recordGoat2ThreadCardMeta(wire, {
              threadId: savedCard.id, appliedSeq: savedCard.appliedSeq, cwd: savedCard.engine.cwd,
              projectId: savedCard.projectId, followUpMode: savedCard.followUpMode,
            });
            rememberRemoteMachine(wire, savedCard.machine);
          }
        } else if (restoredBaseline !== undefined) {
          const restoredEntries = Array.isArray(restoredBaseline.cards)
            ? restoredBaseline.cards
            : (restoredBaseline.cards as ReadonlyMap<string, ThreadCard>).values();
          for (const restoredCard of restoredEntries) {
            if (!includeRemote && restoredCard.machine) continue;
            cards.set(cardStoreKey(restoredCard.id, restoredCard.machine), restoredCard);
            rememberRemoteMachine(wire, restoredCard.machine);
            recordGoat2ThreadCard(wire, restoredCard);
            if (!restoredCard.machine) {
              recordGoat2ThreadCardMeta(wire, {
                threadId: restoredCard.id,
                appliedSeq: restoredCard.appliedSeq,
                cwd: restoredCard.engine.cwd,
                projectId: restoredCard.projectId,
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
        let docks = dockOf(inbox, includeRemote);
        let lastCursor: CardCursor | null = subscribeAfter;
        let lastPersistedCursor: CardCursor | null | undefined = undefined;
        let readyProjects = false;
        let readyInbox = false;
        let caughtUp = false;
        let live = false;
        let timedOut = false;
        let wasReset = false;
        let closed = false;
        let sequence = exactResume && saved !== undefined ? saved.lastSequence : 0;
        const catchupDirtyCards = new Set<string>();
        const dirtyCardIds = new Set<string>();
        let cardFlushTimer: ReturnType<typeof setTimeout> | null = null;

        const next = () => ++sequence;
        const emit = (items: ReadonlyArray<OrchestrationV2ShellStreamItem>) => {
          if (closed) return;
          for (const item of items) Queue.offerUnsafe(queue, item);
        };
        const persistCursorIfChanged = () => {
          if (saveCursorHook === undefined && saveBaselineHook === undefined) return;
          if (lastPersistedCursor !== undefined && valuesEqual(lastPersistedCursor, lastCursor)) return;
          lastPersistedCursor = lastCursor;
          if (saveCursorHook !== undefined) {
            try {
              const result = saveCursorHook(envId, lastCursor);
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
                lastCursor !== null
                  ? { cursor: lastCursor, cards: [...cards.values()], inbox: [...inbox] }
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
        const saveCursorStore = (disconnectedUnexpectedly = false) => {
          cursorStore.set(envId, {
            cursor: lastCursor,
            cards: new Map(cards),
            realProjects: new Map(realProjects),
            inbox: [...inbox],
            lastSequence: sequence,
            disconnectedUnexpectedly,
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
          const id = remoteFolderProjectIdOf(card);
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
        ) => {
          const card = cards.get(key);
          const before = shells.get(key);
          const shell =
            computed !== undefined
              ? computed
              : card
                ? projectCard(card, cards, inbox, envId, wire.hostNodeId, undefined, getGoat2ThreadVisit(wire, key))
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
          const localActiveChildren = indexActiveBackgroundChildren(cards.values());
          for (const [key, card] of cards) {
            const shell = projectCard(
              card,
              cards,
              inbox,
              envId,
              wire.hostNodeId,
              localActiveChildren,
              getGoat2ThreadVisit(wire, key),
            );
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
          const localActiveChildren = indexActiveBackgroundChildren(cards.values());
          const touchedFolders = new Set<string>();
          const computedShells = new Map<string, OrchestrationV2ThreadShell | null>();
          for (const key of ids) {
            const oldFolder = removeFromFolder(key);
            if (oldFolder) touchedFolders.add(oldFolder);
            const card = cards.get(key);
            const shell = card
              ? projectCard(
                  card,
                  cards,
                  inbox,
                  envId,
                  wire.hostNodeId,
                  localActiveChildren,
                  getGoat2ThreadVisit(wire, key),
                )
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

        yield* Effect.acquireRelease(
          Effect.sync(() => {
            beginGoat2BotsSync(wire);
          }),
          () =>
            Effect.sync(() => {
              closed = true;
              cancelCardFlush();
              endGoat2BotsSync(wire);
            }),
        );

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

        const visitSignals = Stream.callback<Signal>((visitQueue) =>
          Effect.acquireRelease(
            Effect.sync(() =>
              onGoat2ThreadVisitChange(wire, (cardKey) => {
                Queue.offerUnsafe(visitQueue, { source: "visit", cardKey });
              }),
            ),
            (unsubscribe) => Effect.sync(unsubscribe),
          ),
        );

        const signals = Stream.mergeAll(
          [
            wire
              .subscribe({ type: "subscribe_cards", after: subscribeAfter, includeRemote })
              .pipe(Stream.map((frame): Signal => ({ source: "cards", frame }))),
            optional("projects"),
            optional("inbox"),
            visitSignals,
            Stream.fromEffect(Effect.sleep("3 seconds").pipe(Effect.as({ source: "timeout" as const }))),
          ],
          { concurrency: "unbounded" },
        );

        const handleSignal = (signal: Signal) =>
          Effect.sync(() => {
            if (closed) return;
            const out: Array<OrchestrationV2ShellStreamItem> = [];

            if (signal.source === "visit") {
              if (!cards.has(signal.cardKey)) return;
              if (live) {
                dirtyCardIds.add(signal.cardKey);
                flushPendingCards();
              } else if (exactResume && !wasReset) {
                catchupDirtyCards.add(signal.cardKey);
              }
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
              realProjects = nextProjects;
              readyProjects = true;
              if (live) {
                emit(out);
                saveCursorStore();
                return;
              }
            } else if (signal.source === "inbox") {
              if (signal.frame.type !== "inbox") return;
              if (live) flushPendingCards();
              inbox = [...signal.frame.items];
              readyInbox = true;
              const nextDocks = dockOf(inbox, includeRemote);
              const touched = new Set<string>();
              for (const [key, request] of nextDocks) if (docks.get(key) !== request) touched.add(key);
              for (const key of docks.keys()) if (!nextDocks.has(key)) touched.add(key);
              docks = nextDocks;
              if (live) {
                for (const key of touched) if (cards.has(key)) reproject(key, out, true);
                emit(out);
                saveCursorStore();
                return;
              }
              if (exactResume && !wasReset) {
                for (const key of touched) if (cards.has(key)) catchupDirtyCards.add(key);
              }
            } else if ("frame" in signal) {
              const f = signal.frame;
              if (f.type === "cards_reset") {
                if (f.machine) {
                  if (!includeRemote) return;
                  const resetNodeId = f.machine.nodeId;
                  const removedKeys = new Set<string>();
                  for (const [key, existing] of cards) {
                    if (existing.machine?.nodeId === resetNodeId) {
                      cards.delete(key);
                      removeGoat2ThreadCard(wire, existing.id, existing.machine);
                      removedKeys.add(key);
                    }
                  }
                  if (lastCursor?.remotes?.some((remote) => remote.nodeId === resetNodeId)) {
                    const remotes = lastCursor.remotes.filter((remote) => remote.nodeId !== resetNodeId);
                    lastCursor = { epoch: lastCursor.epoch, cardSeq: lastCursor.cardSeq, ...(remotes.length > 0 ? { remotes } : {}) };
                  }
                  if (removedKeys.size > 0) {
                    if (live) {
                      for (const key of removedKeys) dirtyCardIds.add(key);
                      flushPendingCards();
                    } else if (exactResume && !wasReset) {
                      for (const key of removedKeys) catchupDirtyCards.add(key);
                    }
                  }
                  saveCursorStore();
                  return;
                }
                cancelCardFlush();
                catchupDirtyCards.clear();
                cards.clear();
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
                return;
              } else if (f.type === "bot_removed") {
                applyGoat2BotRemoved(wire, f.botId);
                return;
              } else if (f.type === "cards_caught_up") {
                markGoat2BotsSnapshotReady(wire);
                if (live) {
                  flushPendingCards();
                  lastCursor = f.cursor;
                  caughtUp = true;
                  saveCursorStore();
                  return;
                }
                lastCursor = f.cursor;
                caughtUp = true;
              } else if (f.type === "card_changed") {
                if (!includeRemote && f.card.machine) return;
                const key = cardStoreKey(f.card.id, f.card.machine);
                const previous = cards.get(key);
                if (previous && previous.cardSeq > f.card.cardSeq) return;
                cards.set(key, f.card);
                rememberRemoteMachine(wire, f.card.machine);
                recordGoat2ThreadCard(wire, f.card);
                if (!f.card.machine) {
                  recordGoat2ThreadCardMeta(wire, {
                    threadId: f.card.id,
                    appliedSeq: f.card.appliedSeq,
                    cwd: f.card.engine.cwd,
                    projectId: f.card.projectId,
                    followUpMode: f.card.followUpMode,
                    ...(f.card.openAsks !== undefined ? { openAsks: f.card.openAsks } : {}),
                  });
                  if (f.card.botId !== null) notifyGoat2BotTaskChange(wire);
                }
                const parentKey = f.card.parent?.threadId
                  ? cardStoreKey(f.card.parent.threadId, f.card.machine)
                  : null;
                if (live) {
                  dirtyCardIds.add(key);
                  if (parentKey !== null) dirtyCardIds.add(parentKey);
                  scheduleCardFlush();
                  return;
                }
                if (exactResume && !wasReset) {
                  catchupDirtyCards.add(key);
                  if (parentKey !== null) catchupDirtyCards.add(parentKey);
                }
              } else if (f.type === "card_removed") {
                if (!includeRemote && f.machine) return;
                const key = cardStoreKey(f.threadId, f.machine);
                const previous = cards.get(key);
                if (!previous) return;
                cards.delete(key);
                removeGoat2ThreadCard(wire, f.threadId, f.machine);
                if (!f.machine) removeGoat2ThreadMeta(wire, f.threadId);
                const parentKey = previous.parent?.threadId
                  ? cardStoreKey(previous.parent.threadId, previous.machine)
                  : null;
                if (live) {
                  dirtyCardIds.add(key);
                  if (parentKey !== null) dirtyCardIds.add(parentKey);
                  scheduleCardFlush();
                  return;
                }
                if (exactResume && !wasReset) {
                  catchupDirtyCards.add(key);
                  if (parentKey !== null) catchupDirtyCards.add(parentKey);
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

        yield* Stream.runForEach(signals, handleSignal).pipe(
          Effect.onExit((exit) =>
            Effect.sync(() => {
              if (closed) return;
              if (Exit.isFailure(exit)) {
                cancelCardFlush();
                const err = Cause.squash(exit.cause);
                if (err instanceof Goat2WireClosedError && err.code !== 1000) {
                  const existing = cursorStore.get(envId);
                  if (existing !== undefined) existing.disconnectedUnexpectedly = true;
                }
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
  );
}

export const registerGoat2Methods = () => ({
  [ORCHESTRATION_V2_WS_METHODS.subscribeShell]: (wire: Wire, input: unknown) =>
    subscribeGoat2Shell(wire, input as OrchestrationV2SubscribeShellInput, { includeRemote: true }),
  [ORCHESTRATION_V2_WS_METHODS.subscribeThread]: (wire: Wire, input: unknown) =>
    subscribeGoat2Thread(wire, input as OrchestrationV2SubscribeThreadInput),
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
  ...registerGoat2DecisionMethods(),
});
