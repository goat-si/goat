import {
  ORCHESTRATION_V2_WS_METHODS,
  type OrchestrationProjectShell,
  type OrchestrationV2Command,
  type OrchestrationV2GetTurnItemInput,
  type OrchestrationV2ShellStreamItem,
  type OrchestrationV2SubscribeShellInput,
  type OrchestrationV2SubscribeThreadInput,
  type OrchestrationV2ThreadForkInput,
  type OrchestrationV2ThreadLaunchInput,
  type OrchestrationV2ThreadShell,
} from "@goat/contracts";
import type { CardCursor, DecisionItem, Project, ThreadCard } from "@goat2/contracts-rs";
import { Cause, Effect, Exit, Queue, Stream } from "effect";
import { dispatchGoat2Command, forkGoat2Thread, getGoat2TurnItem, launchGoat2Thread } from "./commandMethod.ts";
import { registerGoat2DecisionMethods } from "./decisionMethod.ts";
import type { HostFrame } from "./frames.ts";
import { folderProjectIdOf, folderProjectShell, projectThreadShell, realProjectShells } from "./shellProjection.ts";
import {
  GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD,
  loadEarlierGoat2ThreadHistory,
  subscribeGoat2Thread,
  type LoadEarlierGoat2ThreadHistoryInput,
} from "./threadMethod.ts";
import { Goat2SubscriptionError, Goat2WireClosedError, type makeGoat2Wire } from "./wire.ts";

export const CARD_UPDATE_BATCH_MS = 250;

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type Signal = { source: "cards" | "projects" | "inbox"; frame: HostFrame } | { source: "projects-refused" | "inbox-refused" | "timeout" };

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

export interface SubscribeGoat2ShellOptions {
  readonly cursorStore?: Goat2ShellCursorStore;
  readonly cardUpdateBatchMs?: number;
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

const dockOf = (inbox: readonly DecisionItem[]) => {
  const docks = new Map<string, string>();
  for (const item of inbox) if (!item.machine && item.status === "open" && item.dock?.requestId) docks.set(item.dock.threadId, item.dock.requestId);
  return docks;
};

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
        const subscribeAfter: CardCursor | null = resumingWire && saved !== undefined ? saved.cursor : null;

        const cards = new Map<string, ThreadCard>(resumingWire && saved !== undefined ? saved.cards : undefined);
        const shells = new Map<string, OrchestrationV2ThreadShell>();
        const folders = new Map<string, Map<string, ThreadCard>>();
        const cardFolder = new Map<string, string>();
        const folderShells = new Map<string, OrchestrationProjectShell>();
        let realProjects: Map<string, OrchestrationProjectShell> = new Map(
          resumingWire && saved !== undefined ? saved.realProjects : undefined,
        );
        const baselineRealProjects = new Map(realProjects);
        let inbox: Array<DecisionItem> = resumingWire && saved !== undefined ? [...saved.inbox] : [];
        let docks = dockOf(inbox);
        let lastCursor: CardCursor | null = resumingWire && saved !== undefined ? saved.cursor : null;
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
        const saveCursorStore = (disconnectedUnexpectedly = false) => {
          cursorStore.set(envId, {
            cursor: lastCursor,
            cards: new Map(cards),
            realProjects: new Map(realProjects),
            inbox: [...inbox],
            lastSequence: sequence,
            disconnectedUnexpectedly,
          });
        };
        const cancelCardFlush = () => {
          if (cardFlushTimer !== null) {
            clearTimeout(cardFlushTimer);
            cardFlushTimer = null;
          }
          dirtyCardIds.clear();
        };

        const joinFolder = (card: ThreadCard): string | null => {
          const id = folderProjectIdOf(card);
          if (id) {
            const group = folders.get(id) ?? new Map<string, ThreadCard>();
            group.set(card.id, card);
            folders.set(id, group);
          }
          return id;
        };
        const removeFromFolder = (cardId: string): string | null => {
          const id = cardFolder.get(cardId);
          if (id === undefined) return null;
          cardFolder.delete(cardId);
          const group = folders.get(id);
          group?.delete(cardId);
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
            if (shouldEmit && JSON.stringify(before) !== JSON.stringify(shell)) {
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
          id: string,
          out: Array<OrchestrationV2ShellStreamItem>,
          shouldEmit: boolean,
          computed?: OrchestrationV2ThreadShell | null,
        ) => {
          const card = cards.get(id);
          const before = shells.get(id);
          const shell = computed !== undefined ? computed : card ? projectThreadShell(card, cards, inbox) : null;
          if (shell) shells.set(id, shell);
          else shells.delete(id);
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
          for (const card of cards.values()) {
            const shell = projectThreadShell(card, cards, inbox);
            if (shell) {
              shells.set(card.id, shell);
              const folderId = joinFolder(card);
              if (folderId) cardFolder.set(card.id, folderId);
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
          const touchedFolders = new Set<string>();
          const computedShells = new Map<string, OrchestrationV2ThreadShell | null>();
          for (const id of ids) {
            const oldFolder = removeFromFolder(id);
            if (oldFolder) touchedFolders.add(oldFolder);
            const card = cards.get(id);
            const shell = card ? projectThreadShell(card, cards, inbox) : null;
            computedShells.set(id, shell);
            if (shell !== null && card !== undefined) {
              const newFolder = joinFolder(card);
              if (newFolder) {
                cardFolder.set(id, newFolder);
                touchedFolders.add(newFolder);
              }
            }
          }
          // New/updated folder projects go out before the threads that name them.
          for (const folderId of touchedFolders) {
            if (folders.has(folderId)) refreshFolder(folderId, out, shouldEmit);
          }
          for (const id of ids) {
            reproject(id, out, shouldEmit, computedShells.get(id) ?? null);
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

        if (resumingWire) {
          rebuild();
        }

        yield* Effect.acquireRelease(Effect.void, () =>
          Effect.sync(() => {
            closed = true;
            cancelCardFlush();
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

        const signals = Stream.mergeAll(
          [
            wire
              .subscribe({ type: "subscribe_cards", after: subscribeAfter })
              .pipe(Stream.map((frame): Signal => ({ source: "cards", frame }))),
            optional("projects"),
            optional("inbox"),
            Stream.fromEffect(Effect.sleep("3 seconds").pipe(Effect.as({ source: "timeout" as const }))),
          ],
          { concurrency: "unbounded" },
        );

        const handleSignal = (signal: Signal) =>
          Effect.sync(() => {
            if (closed) return;
            const out: Array<OrchestrationV2ShellStreamItem> = [];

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
              if (live) {
                for (const [id, p] of realProjects) {
                  if (!nextProjects.has(id)) out.push({ kind: "project.removed", sequence: next(), projectId: p.id });
                }
                for (const [id, p] of nextProjects) {
                  if (JSON.stringify(realProjects.get(id)) !== JSON.stringify(p)) {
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
              const nextDocks = dockOf(inbox);
              const touched = new Set<string>();
              for (const [thread, request] of nextDocks) if (docks.get(thread) !== request) touched.add(thread);
              for (const thread of docks.keys()) if (!nextDocks.has(thread)) touched.add(thread);
              docks = nextDocks;
              if (live) {
                for (const id of touched) if (cards.has(id)) reproject(id, out, true);
                emit(out);
                saveCursorStore();
                return;
              }
              if (exactResume && !wasReset) {
                for (const id of touched) if (cards.has(id)) catchupDirtyCards.add(id);
              }
            } else if ("frame" in signal) {
              const f = signal.frame;
              if (f.type === "cards_reset") {
                if (f.machine) return; // includeRemote is off on the phone router
                cancelCardFlush();
                catchupDirtyCards.clear();
                cards.clear();
                shells.clear();
                folders.clear();
                cardFolder.clear();
                folderShells.clear();
                lastCursor = null;
                caughtUp = false;
                live = false;
                wasReset = true;
                saveCursorStore();
                return;
              } else if (f.type === "cards_caught_up") {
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
                if (f.card.machine) return;
                const previous = cards.get(f.card.id);
                if (previous && previous.cardSeq > f.card.cardSeq) return;
                cards.set(f.card.id, f.card);
                if (live) {
                  dirtyCardIds.add(f.card.id);
                  scheduleCardFlush();
                  return;
                }
                if (exactResume && !wasReset) catchupDirtyCards.add(f.card.id);
              } else if (f.type === "card_removed") {
                if (f.machine) return;
                const previous = cards.get(f.threadId);
                if (!previous) return;
                cards.delete(f.threadId);
                if (live) {
                  dirtyCardIds.add(f.threadId);
                  scheduleCardFlush();
                  return;
                }
                if (exactResume && !wasReset) catchupDirtyCards.add(f.threadId);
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
                  if (JSON.stringify(baselineRealProjects.get(id)) !== JSON.stringify(p)) {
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
    subscribeGoat2Shell(wire, input as OrchestrationV2SubscribeShellInput),
  [ORCHESTRATION_V2_WS_METHODS.subscribeThread]: (wire: Wire, input: unknown) =>
    subscribeGoat2Thread(wire, input as OrchestrationV2SubscribeThreadInput),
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
