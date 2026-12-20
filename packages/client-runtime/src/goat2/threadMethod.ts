import {
  EventId,
  OrchestrationV2DomainEvent,
  OrchestrationV2GetThreadProjectionError,
  type OrchestrationV2ConversationMessage,
  type OrchestrationV2GetThreadProjectionInput,
  type OrchestrationV2ProviderThread,
  type OrchestrationV2SubscribeThreadInput,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadStreamItem,
  type OrchestrationV2TurnItem,
  type ThreadId,
} from "@goat2/contracts";
import {
  couldBeBotNoReplyPlaceholderPrefix,
  isBotNoReplyPlaceholder,
  threadCursorEquals,
  usageLimitRecovery,
  type UsageLimitRecovery,
} from "@goat2/client";
import {
  isKnownTurnItem,
  type LogLine,
  type ReplayGap,
  type ThreadCard,
  type ThreadCursor,
  type TurnItem,
} from "@goat2/contracts-rs";
import {
  htmlRenderFromToolItem,
  mcpAppFromToolItem,
  toolOutputImageBlocks,
} from "@goat2/shared/toolOutput";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import type { ThreadHistoryLoadEarlierResult } from "../state/threadHistoryController.ts";
import type { FrameOf, HostFrame } from "./frames.ts";
import { setGoat2PromptSuggestion } from "./promptSuggestions.ts";
import {
  decodeRemoteMachineThreadId,
  encodeRemoteMachineThreadId,
  wireThread,
} from "./remoteThreadIdentity.ts";
import {
  getGoat2ProviderCapabilities,
  getGoat2ProviderHandoff,
  getGoat2ProvidersState,
  goat2ProviderSwitchKey,
  onGoat2ProvidersStateChange,
} from "./providersConfig.ts";
import {
  clearGoat2OpenRequest,
  getGoat2ChildCards,
  getGoat2ThreadCard,
  onGoat2ChildCardsChange,
  onGoat2ThreadCardChange,
  recordGoat2AttachmentThread,
  recordGoat2CheckpointTurn,
  recordGoat2OpenRequest,
  recordGoat2Subagent,
  recordGoat2ThreadQueue,
  recordGoat2ThreadSeq,
} from "./threadRegistry.ts";
import {
  applyHistoryBackfill,
  applyItemStarted,
  applyTextAppend,
  applyThreadCaughtUp,
  applyThreadEvent,
  applyThreadEvents,
  applyThreadPage,
  applyThreadReset,
  applyThreadUsage,
  DEFAULT_THREAD_PAGE_LIMIT,
  earlierHistoryBeforeSeq,
  emptyThreadState,
  GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD,
  hasEarlierThreadHistory,
  hasVisibleTimelineContent,
  isGoat2BotThreadProjection,
  MAX_EXPANDED_THREAD_LINES,
  MAX_IN_MEMORY_THREAD_LINES,
  newestRunId,
  projectGoat2Thread,
  type Goat2ThreadState,
} from "./threadProjection.ts";
import { deriveGoat2PendingQueueIds } from "./threadProjectionQueue.ts";
import { goat2PostResultRunIds } from "./threadProjectionUserNotified.ts";
import { recordGoat2BotModelPolicyLines } from "./botModelPolicyMethods.ts";
import { makePersistThrottle } from "./shellLive.ts";
import {
  createIncrementalThreadStreamCache,
  findProjectedItem,
  findProjectedMessage,
} from "./threadStreamCache.ts";
import {
  Goat2ReadError,
  Goat2SubscriptionError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

export {
  DEFAULT_THREAD_PAGE_LIMIT,
  GOAT2_LOAD_EARLIER_THREAD_HISTORY_METHOD,
  MAX_EXPANDED_THREAD_LINES,
  MAX_IN_MEMORY_THREAD_LINES,
};

export const TEXT_APPEND_BATCH_MS = 100;
export const THREAD_BASELINE_PERSIST_EVERY_MS = 15_000;

export type Goat2Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;

export interface ReadGoat2ThreadPageResult {
  readonly state: Goat2ThreadState;
  readonly projection: OrchestrationV2ThreadProjection;
  readonly hasMore: boolean;
  readonly lines: ReadonlyArray<LogLine>;
}

export interface BackfillGoat2ReplayGapResult {
  readonly state: Goat2ThreadState;
  readonly projection: OrchestrationV2ThreadProjection;
  readonly hasMore: boolean;
  readonly nextBeforeSeq: number | null;
  readonly lines: ReadonlyArray<LogLine>;
  readonly replayGap: ReplayGap | null;
}

export interface LoadEarlierGoat2ThreadHistoryInput {
  readonly threadId: string;
  readonly throughEntryId?: string;
  readonly limit?: number;
}

export interface Goat2ThreadCursorEntry {
  readonly cursor: ThreadCursor;
  readonly state: Goat2ThreadState;
  readonly lastSequence: number;
  /**
   * The providers state the last emitted snapshot was projected with (goat2ProviderSwitchKey).
   * A resume without replay keeps the client's snapshot, so it is projected again when this
   * differs from the current key. Absent: unknown.
   */
  readonly providerSwitchKey?: string;
  /** The own ThreadCard last projected into the retained snapshot, for clean resume diffing. */
  readonly lastProjectedOwnCard?: ThreadCard | null;
}

export interface Goat2ThreadCursorStore {
  readonly get: (environmentId: string, threadId: string) => Goat2ThreadCursorEntry | undefined;
  readonly set: (environmentId: string, threadId: string, entry: Goat2ThreadCursorEntry) => void;
  readonly delete: (environmentId: string, threadId: string) => void;
  readonly clear: () => void;
  /**
   * Drops every entry `keep` rejects and returns how many went (PERF-P1-06: memory warnings).
   * Optional so custom stores keep compiling; a store without it is left alone.
   */
  readonly retainOnly?: (keep: (environmentId: string, threadId: string) => boolean) => number;
}

export interface Goat2ThreadCursorPersistence {
  readonly loadCursor: (
    environmentId: string,
    threadId: string,
  ) => ThreadCursor | null | undefined | Promise<ThreadCursor | null | undefined>;
  readonly saveCursor: (
    environmentId: string,
    threadId: string,
    cursor: ThreadCursor | null,
  ) => void | Promise<void>;
  readonly loadBaseline?: (
    environmentId: string,
    threadId: string,
  ) => Goat2ThreadBaseline | null | undefined | Promise<Goat2ThreadBaseline | null | undefined>;
  readonly saveBaseline?: (
    environmentId: string,
    threadId: string,
    baseline: Goat2ThreadBaseline | null,
  ) => void | Promise<void>;
}

export interface Goat2ThreadBaseline {
  readonly cursor: ThreadCursor;
  readonly state: Goat2ThreadState;
}

export interface SubscribeGoat2ThreadOptions {
  readonly cursorStore?: Goat2ThreadCursorStore;
  readonly textAppendBatchMs?: number;
  readonly baselinePersistEveryMs?: number;
  readonly initialState?: Goat2ThreadBaseline;
  readonly loadCursor?: Goat2ThreadCursorPersistence["loadCursor"];
  readonly saveCursor?: Goat2ThreadCursorPersistence["saveCursor"];
  readonly loadBaseline?: Goat2ThreadCursorPersistence["loadBaseline"];
  readonly saveBaseline?: Goat2ThreadCursorPersistence["saveBaseline"];
  readonly projectThread?: (state: Goat2ThreadState) => OrchestrationV2ThreadProjection;
  /** One-shot read-only snapshot mode: does not register a controller or touch shared cursor storage. */
  readonly ephemeral?: boolean;
}

export const THREAD_CURSOR_STORE_MAX_ENTRIES = 24;

export function createGoat2ThreadCursorStore(
  maxEntries: number = THREAD_CURSOR_STORE_MAX_ENTRIES,
): Goat2ThreadCursorStore {
  const cap = Math.max(1, Math.floor(maxEntries));
  const entries = new Map<string, Goat2ThreadCursorEntry>();
  const keyOf = (environmentId: string, threadId: string) => `${environmentId}\0${threadId}`;
  return {
    get: (environmentId, threadId) => {
      const key = keyOf(environmentId, threadId);
      const entry = entries.get(key);
      if (entry !== undefined) {
        entries.delete(key);
        entries.set(key, entry);
      }
      return entry;
    },
    set: (environmentId, threadId, entry) => {
      const key = keyOf(environmentId, threadId);
      entries.delete(key);
      entries.set(key, entry);
      while (entries.size > cap) {
        const oldest = entries.keys().next().value;
        if (oldest === undefined) break;
        entries.delete(oldest);
      }
    },
    delete: (environmentId, threadId) => { entries.delete(keyOf(environmentId, threadId)); },
    clear: () => { entries.clear(); },
    retainOnly: (keep) => {
      let dropped = 0;
      for (const key of [...entries.keys()]) {
        const split = key.indexOf("\0");
        if (keep(key.slice(0, split), key.slice(split + 1))) continue;
        entries.delete(key);
        dropped += 1;
      }
      return dropped;
    },
  };
}

const defaultThreadCursorStore = createGoat2ThreadCursorStore();
const retiredOwners = new Map<string, number>();
export function retireGoat2ThreadCursor(id: string): void {
  retiredOwners.set(id, (retiredOwners.get(id) ?? 0) + 1);
  defaultThreadCursorStore.retainOnly?.((owner) => owner !== id);
}
let defaultThreadCursorPersistence: Goat2ThreadCursorPersistence | null = null;
// Threads with a live (non-ephemeral) subscription, by `${environmentId}\0${threadId}`, counted so two
// screens on one thread keep it until both close.
const liveThreadSubscriptions = new Map<string, number>();
const liveThreadKey = (environmentId: string, threadId: string) => `${environmentId}\0${threadId}`;

/**
 * Memory warning eviction (PERF-P1-06): drops the in-memory history of every thread without a live
 * subscription from the default cursor store. Those entries only speed up a reopen; a reopened
 * thread resumes from its persisted baseline or the host. Returns the number of threads dropped.
 */
export function trimDefaultGoat2ThreadCursorStore(): number {
  return (
    defaultThreadCursorStore.retainOnly?.((environmentId, threadId) =>
      liveThreadSubscriptions.has(liveThreadKey(environmentId, threadId)),
    ) ?? 0
  );
}

export function setDefaultGoat2ThreadCursorPersistence(
  persistence: Goat2ThreadCursorPersistence | null,
): void {
  defaultThreadCursorPersistence = persistence;
}

export function clearDefaultGoat2ThreadCursorStoreForTests(): void {
  defaultThreadCursorStore.clear();
}

const isPromiseLike = <T>(value: unknown): value is PromiseLike<T> =>
  value !== null &&
  (typeof value === "object" || typeof value === "function") &&
  "then" in value &&
  typeof (value as { then?: unknown }).then === "function";

interface ActiveThreadController {
  readonly getState: () => Goat2ThreadState;
  readonly getProjection: () => OrchestrationV2ThreadProjection;
  readonly isClosed: () => boolean;
  readonly isLive: () => boolean;
  readonly isInFlight: () => boolean;
  readonly beginPageLoad: () => { readonly generation: number; readonly loadId: number } | null;
  readonly endPageLoad: (loadId: number) => void;
  readonly applyLoadedPage: (generation: number, frame: FrameOf<HostFrame, "page">, beforeSeq?: number) => boolean;
  readonly applyLoadedBackfill: (generation: number, frame: FrameOf<HostFrame, "history_backfill">) => boolean;
}

const activeThreadControllers = new WeakMap<Goat2Wire, Map<string, ActiveThreadController>>();

const registerActiveController = (wire: Goat2Wire, threadId: string, controller: ActiveThreadController) => {
  let byThread = activeThreadControllers.get(wire);
  if (byThread === undefined) {
    byThread = new Map();
    activeThreadControllers.set(wire, byThread);
  }
  byThread.set(threadId, controller);
};

const unregisterActiveController = (wire: Goat2Wire, threadId: string, controller: ActiveThreadController) => {
  const byThread = activeThreadControllers.get(wire);
  if (byThread?.get(threadId) === controller) {
    byThread.delete(threadId);
  }
};

// The phone follows the existing thread subscription; it must not start a second controller.
const recoveryListeners = new WeakMap<Goat2Wire, Map<string, Set<(state: Goat2ThreadState | null) => void>>>();

function notifyRecovery(wire: Goat2Wire, threadId: string, state: Goat2ThreadState | null) {
  for (const listener of recoveryListeners.get(wire)?.get(threadId) ?? []) listener(state);
}

export function recoveryForGoat2ThreadState(state: Goat2ThreadState): UsageLimitRecovery | null {
  const requests = new Map((state.checkpointFold?.openRequests ?? []).map((request) => [request.requestId, request]));
  const foldSeq = state.checkpointFold === null ? 0 : (state.checkpointFoldSeq ?? state.cursor?.seq ?? 0);
  for (const line of state.lines) {
    if (line.seq <= foldSeq) continue;
    if (line.type === "checkpoint") {
      requests.clear();
      for (const request of line.fold.openRequests) requests.set(request.requestId, request);
    }
    if (line.type === "request.opened") requests.set(line.requestId, line);
    if (line.type === "request.resolved") requests.delete(line.requestId);
  }
  return usageLimitRecovery([...requests.values()], state.lines);
}

/** The thread's usage-limit recovery: null when there is none, undefined while no live subscription holds the thread. */
export function subscribeGoat2UsageLimitRecovery(wire: Goat2Wire, input: { threadId: string }) {
  return Stream.callback<UsageLimitRecovery | null | undefined, never>((queue) => Effect.acquireRelease(
    Effect.sync(() => {
      let byThread = recoveryListeners.get(wire);
      if (!byThread) { byThread = new Map(); recoveryListeners.set(wire, byThread); }
      let listeners = byThread.get(input.threadId);
      if (!listeners) { listeners = new Set(); byThread.set(input.threadId, listeners); }
      const publish = (state: Goat2ThreadState | null) => {
        if (!state) { Queue.offerUnsafe(queue, undefined); return; }
        Queue.offerUnsafe(queue, recoveryForGoat2ThreadState(state));
      };
      listeners.add(publish);
      publish(activeThreadControllers.get(wire)?.get(input.threadId)?.getState() ?? null);
      return () => { listeners.delete(publish); if (listeners.size === 0) byThread.delete(input.threadId); };
    }),
    (cleanup) => Effect.sync(cleanup),
  ));
}

const MIN_PAGE_LIMIT = 1;
const MAX_PAGE_LIMIT = 256;

const pageForThread = (frame: FrameOf<HostFrame, "page">, id: string) => {
  const target = wireThread(id);
  if (frame.threadId !== target.threadId || frame.machine?.nodeId !== target.machine?.nodeId) return null;
  return { ...frame, threadId: id };
};

const clampPageLimit = (limit: number | undefined): number => {
  const value = limit === undefined || !Number.isFinite(limit) ? DEFAULT_THREAD_PAGE_LIMIT : Math.floor(limit);
  return Math.max(MIN_PAGE_LIMIT, Math.min(MAX_PAGE_LIMIT, value));
};

const readErrorMessage = (
  error: Goat2ReadError | Goat2WireClosedError | Goat2WireError,
  fallback: string,
): string => {
  const raw = error instanceof Goat2WireClosedError ? (error.reason || error.message) : error.message;
  return typeof raw === "string" && raw.trim().length > 0 ? raw : fallback;
};

// Payloads here are already schema-validated by threadProjection/threadStreamCache, so construct
// the domain events directly instead of re-decoding growing markdown/tool bodies on every 100ms delta.
const makeTurnItemEvent = (
  seq: number,
  threadId: ThreadId,
  item: OrchestrationV2TurnItem,
): OrchestrationV2DomainEvent => ({
  id: EventId.make(`goat2-evt-${seq}`),
  threadId,
  ...(item.runId !== null ? { runId: item.runId } : {}),
  occurredAt: item.updatedAt,
  type: "turn-item.updated",
  payload: item,
});

const makeMessageEvent = (
  seq: number,
  threadId: ThreadId,
  message: OrchestrationV2ConversationMessage,
): OrchestrationV2DomainEvent => ({
  id: EventId.make(`goat2-evt-${seq}`),
  threadId,
  ...(message.runId !== null ? { runId: message.runId } : {}),
  occurredAt: message.updatedAt,
  type: "message.updated",
  payload: message,
});

const makeProviderThreadEvent = (
  seq: number,
  threadId: ThreadId,
  providerThread: OrchestrationV2ProviderThread,
): OrchestrationV2DomainEvent => ({
  id: EventId.make(`goat2-evt-${seq}`),
  threadId,
  occurredAt: providerThread.updatedAt,
  type: "provider-thread.updated",
  payload: providerThread,
});

const makeDeletedEvent = (
  seq: number,
  projection: OrchestrationV2ThreadProjection,
): OrchestrationV2DomainEvent => {
  const deletedAt = DateTime.nowUnsafe();
  return Schema.decodeUnknownSync(OrchestrationV2DomainEvent)({
    id: EventId.make(`goat2-evt-${seq}`),
    threadId: projection.thread.id,
    occurredAt: deletedAt,
    type: "thread.deleted",
    payload: { ...projection.thread, deletedAt, updatedAt: deletedAt },
  });
};

const backfillForThread = (
  frame: FrameOf<HostFrame, "history_backfill">,
  threadId: string,
): FrameOf<HostFrame, "history_backfill"> | null => {
  const expected = decodeRemoteMachineThreadId(threadId);
  if (expected !== null) {
    return frame.threadId === expected.threadId && frame.machine?.nodeId === expected.nodeId
      ? { ...frame, threadId }
      : null;
  }
  return frame.threadId === threadId && frame.machine === undefined ? frame : null;
};

/** Reads one bounded `history_backfill` slice for `state.replayGap` (or explicit `[fromSeq, beforeSeq)`). */
export function backfillGoat2ReplayGap(
  wire: Goat2Wire,
  state: Goat2ThreadState,
  options: { readonly fromSeq?: number; readonly beforeSeq?: number; readonly limit?: number; readonly maxBytes?: number } = {},
): Effect.Effect<BackfillGoat2ReplayGapResult, Goat2WireError | Goat2WireClosedError | Goat2ReadError> {
  const fromSeq = Math.max(1, Math.floor(options.fromSeq ?? state.replayGap?.fromSeq ?? 1));
  const rawBefore = options.beforeSeq ?? (state.replayGap ? state.replayGap.toSeq + 1 : state.lines[0]?.seq ?? fromSeq + 1);
  const beforeSeq = Math.max(fromSeq + 1, Math.floor(rawBefore));
  const limit = clampPageLimit(options.limit);
  return wire
    .read({
      type: "history_backfill",
      ...wireThread(state.threadId, wire),
      fromSeq,
      beforeSeq,
      limit,
      ...(options.maxBytes !== undefined ? { maxBytes: Math.floor(options.maxBytes) } : {}),
    })
    .pipe(
      Effect.flatMap((frame) => {
        if (frame.type !== "history_backfill") {
          return Effect.fail(new Goat2WireError({ message: `Expected history_backfill frame, received ${frame.type}` }));
        }
        const scoped = backfillForThread(frame, state.threadId);
        if (!scoped) return Effect.fail(new Goat2WireError({ message: "Backfill belongs to another thread or machine" }));
        const nextState = applyHistoryBackfill(state, scoped);
        return Effect.succeed({
          state: nextState,
          projection: projectGoat2Thread(nextState),
          hasMore: scoped.hasMore,
          nextBeforeSeq: scoped.nextBeforeSeq ?? null,
          lines: scoped.lines,
          replayGap: nextState.replayGap ?? null,
        });
      }),
    );
}

/** Reads one older page of log lines for a thread and merges it into `state`. */
export function readGoat2ThreadPage(
  wire: Goat2Wire,
  state: Goat2ThreadState,
  options: { readonly before?: number; readonly limit?: number } = {},
): Effect.Effect<ReadGoat2ThreadPageResult, Goat2WireError | Goat2WireClosedError | Goat2ReadError> {
  const firstSeq = state.lines[0]?.seq;
  const rawBefore = options.before ?? earlierHistoryBeforeSeq(state) ?? firstSeq ?? 1;
  const before = Number.isFinite(rawBefore) && rawBefore >= 1 ? Math.floor(rawBefore) : 1;
  const limit = clampPageLimit(options.limit);
  return wire.read({ type: "read_page", ...wireThread(state.threadId, wire), before, limit }).pipe(
    Effect.flatMap((frame) => {
      if (frame.type !== "page") {
        return Effect.fail(new Goat2WireError({ message: `Expected page frame, received ${frame.type}` }));
      }
      const page = pageForThread(frame, state.threadId);
      if (!page) return Effect.fail(new Goat2WireError({ message: "Page belongs to another thread or machine" }));
      const nextState = applyThreadPage(state, page, { beforeSeq: before });
      return Effect.succeed({
        state: nextState,
        projection: projectGoat2Thread(nextState),
        hasMore: frame.hasMore,
        lines: frame.lines,
      });
    }),
  );
}

/** Loads one earlier page for an active GOAT 2 thread subscription and emits a refreshed snapshot. */
export function loadEarlierGoat2ThreadHistory(
  wire: Goat2Wire,
  input: LoadEarlierGoat2ThreadHistoryInput,
): Effect.Effect<ThreadHistoryLoadEarlierResult> {
  return Effect.suspend(() => {
    const controller = activeThreadControllers.get(wire)?.get(input.threadId);
    if (controller === undefined || controller.isClosed()) {
      return Effect.succeed<ThreadHistoryLoadEarlierResult>({ _tag: "noop" });
    }
    if (controller.isInFlight()) {
      return Effect.succeed<ThreadHistoryLoadEarlierResult>({ _tag: "busy" });
    }
    const state = controller.getState();
    const before = earlierHistoryBeforeSeq(state);
    if (!controller.isLive() || !hasEarlierThreadHistory(state) || before === null) {
      return Effect.succeed<ThreadHistoryLoadEarlierResult>({ _tag: "noop" });
    }
    const remaining = MAX_EXPANDED_THREAD_LINES - state.lines.length;
    if (remaining <= 0) {
      return Effect.succeed<ThreadHistoryLoadEarlierResult>({ _tag: "noop" });
    }
    const token = controller.beginPageLoad();
    if (token === null) {
      return Effect.succeed<ThreadHistoryLoadEarlierResult>({ _tag: "busy" });
    }
    const limit = Math.max(MIN_PAGE_LIMIT, Math.min(clampPageLimit(input.limit ?? DEFAULT_THREAD_PAGE_LIMIT), remaining));

    if (state.replayGap != null) {
      const gap = state.replayGap;
      return wire
        .read({
          type: "history_backfill",
          ...wireThread(input.threadId, wire),
          fromSeq: gap.fromSeq,
          beforeSeq: gap.toSeq + 1,
          limit,
        })
        .pipe(
          Effect.map((frame): ThreadHistoryLoadEarlierResult => {
            if (frame.type !== "history_backfill") {
              controller.endPageLoad(token.loadId);
              return { _tag: "error", message: `Expected history_backfill frame, received ${frame.type}` };
            }
            const scoped = backfillForThread(frame, input.threadId);
            if (!scoped) {
              controller.endPageLoad(token.loadId);
              return { _tag: "error", message: "Backfill belongs to another thread or machine." };
            }
            controller.endPageLoad(token.loadId);
            if (controller.isClosed()) return { _tag: "noop" };
            const nonAdvancing =
              scoped.hasMore &&
              (scoped.nextBeforeSeq !== undefined
                ? scoped.nextBeforeSeq > gap.toSeq
                : scoped.lines.length === 0 || scoped.lines.every((l) => l.seq > gap.toSeq));
            if (nonAdvancing) {
              return { _tag: "error", message: "History did not advance." };
            }
            return controller.applyLoadedBackfill(token.generation, scoped) ? { _tag: "loaded" } : { _tag: "noop" };
          }),
          Effect.catch((error): Effect.Effect<ThreadHistoryLoadEarlierResult> => {
            if (error instanceof Goat2ReadError && (error.code === "bad_frame" || error.code === "remote_outdated")) {
              // Backward compatibility with older hosts that do not support `history_backfill`: fall back to `read_page`.
              return wire.read({ type: "read_page", ...wireThread(input.threadId, wire), before, limit }).pipe(
                Effect.map((frame): ThreadHistoryLoadEarlierResult => {
                  controller.endPageLoad(token.loadId);
                  if (controller.isClosed()) return { _tag: "noop" };
                  if (frame.type !== "page") return { _tag: "error", message: `Expected page frame, received ${frame.type}` };
                  const page = pageForThread(frame, input.threadId);
                  if (!page) return { _tag: "error", message: "Page belongs to another thread or machine." };
                  return controller.applyLoadedPage(token.generation, page, before) ? { _tag: "loaded" } : { _tag: "noop" };
                }),
                Effect.catch((fallbackError): Effect.Effect<ThreadHistoryLoadEarlierResult> => {
                  controller.endPageLoad(token.loadId);
                  return Effect.succeed({ _tag: "error", message: readErrorMessage(fallbackError, "Could not load earlier activity.") });
                }),
              );
            }
            controller.endPageLoad(token.loadId);
            return Effect.succeed({
              _tag: "error",
              message: readErrorMessage(error, "Could not load earlier activity."),
            });
          }),
          Effect.onInterrupt(() => Effect.sync(() => { controller.endPageLoad(token.loadId); })),
        );
    }

    return wire.read({ type: "read_page", ...wireThread(input.threadId, wire), before, limit }).pipe(
      Effect.map((frame): ThreadHistoryLoadEarlierResult => {
        controller.endPageLoad(token.loadId);
        if (controller.isClosed()) return { _tag: "noop" };
        if (frame.type !== "page") {
          return { _tag: "error", message: `Expected page frame, received ${frame.type}` };
        }
        const page = pageForThread(frame, input.threadId);
        if (!page) return { _tag: "error", message: "Page belongs to another thread or machine." };
        const isInternalBranchGap = state.oldestSeq !== null && before > state.oldestSeq;
        if (
          !isInternalBranchGap &&
          frame.hasMore &&
          (frame.lines.length === 0 || frame.lines.every((l) => l.seq >= before))
        ) {
          return { _tag: "error", message: "History did not advance." };
        }
        return controller.applyLoadedPage(token.generation, page, before)
          ? { _tag: "loaded" }
          : { _tag: "noop" };
      }),
      Effect.catch((error): Effect.Effect<ThreadHistoryLoadEarlierResult> => {
        controller.endPageLoad(token.loadId);
        return Effect.succeed({
          _tag: "error",
          message: readErrorMessage(error, "Could not load earlier activity."),
        });
      }),
      Effect.onInterrupt(() => Effect.sync(() => { controller.endPageLoad(token.loadId); })),
    );
  });
}

function threadCardOverlayEqual(
  a: ThreadCard | null | undefined,
  b: ThreadCard | null | undefined,
): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return (
    a.cardSeq === b.cardSeq &&
    Boolean(a.fenced) === Boolean(b.fenced) &&
    a.fenced?.reason === b.fenced?.reason &&
    a.activeRunId === b.activeRunId &&
    a.status === b.status &&
    a.startHold?.runId === b.startHold?.runId &&
    a.startHold?.reason === b.startHold?.reason &&
    a.startHold?.nativeTurnId === b.startHold?.nativeTurnId &&
    a.runStop?.runId === b.runStop?.runId &&
    a.runStop?.requestedAt === b.runStop?.requestedAt &&
    a.runStop?.unresponsiveAt === b.runStop?.unresponsiveAt &&
    a.runStop?.background === b.runStop?.background
  );
}

function ownCardGoalEqual(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return JSON.stringify(a) === JSON.stringify(b);
}

function ownCardEngineDriverEqual(
  a: NonNullable<ThreadCard["engineRef"]>["driver"] | undefined,
  b: NonNullable<ThreadCard["engineRef"]>["driver"] | undefined,
): boolean {
  if (a === b) return true;
  if (typeof a === "object" && a !== null && typeof b === "object" && b !== null) {
    return a.acpRegistry.agentId === b.acpRegistry.agentId;
  }
  return false;
}

function resolveEffectiveCard(
  liveCard: ThreadCard | null,
  snapCard: ThreadCard | null,
): ThreadCard | null {
  if (liveCard === null) return snapCard;
  if (snapCard === null) return liveCard;
  return snapCard.cardSeq > liveCard.cardSeq ? snapCard : liveCard;
}

function effectiveCardOverlayEqual(a: ThreadCard | null, b: ThreadCard | null): boolean {
  if (a === b) return true;
  const aFenced = a?.fenced != null;
  const bFenced = b?.fenced != null;
  if (aFenced !== bFenced) return false;
  const aHold = !aFenced ? a?.startHold : undefined;
  const bHold = !bFenced ? b?.startHold : undefined;
  if (
    aHold?.runId !== bHold?.runId ||
    aHold?.reason !== bHold?.reason ||
    aHold?.nativeTurnId !== bHold?.nativeTurnId
  ) {
    return false;
  }
  // threadProjection.ts:1526 gates startHold on activeRunId matching startHold.runId (or null).
  if (aHold !== undefined) {
    const aApplies = a?.activeRunId == null || a.activeRunId === aHold.runId;
    const bApplies = b?.activeRunId == null || b.activeRunId === aHold.runId;
    if (aApplies !== bApplies) return false;
  }
  const aStop = !aFenced ? a?.runStop : undefined;
  const bStop = !bFenced ? b?.runStop : undefined;
  if (
    aStop?.runId !== bStop?.runId ||
    aStop?.requestedAt !== bStop?.requestedAt ||
    aStop?.unresponsiveAt !== bStop?.unresponsiveAt ||
    aStop?.background !== bStop?.background
  ) {
    return false;
  }
  return (a?.botId ?? null) === (b?.botId ?? null) && (a?.kind ?? null) === (b?.kind ?? null);
}

function directCardOverlayEqual(a: ThreadCard | null, b: ThreadCard | null): boolean {
  if (a === b) return true;
  return (
    (a?.fenced != null) === (b?.fenced != null) &&
    a?.fenced?.at === b?.fenced?.at &&
    a?.fenced?.reason === b?.fenced?.reason &&
    ownCardEngineDriverEqual(a?.engineRef?.driver, b?.engineRef?.driver) &&
    a?.engineRef?.id === b?.engineRef?.id &&
    ownCardGoalEqual(
      a !== null ? Reflect.get(a, "goal") : undefined,
      b !== null ? Reflect.get(b, "goal") : undefined,
    )
  );
}

function stateNewestSeq(state: Goat2ThreadState): number {
  const lastLineSeq = state.lines[state.lines.length - 1]?.seq ?? 0;
  return Math.max(lastLineSeq, state.checkpointFoldSeq ?? 0);
}

// Matches threadProjection.ts:1146-1151: only the newest run determines activeRunId.
function logHasActiveRun(state: Goat2ThreadState): boolean {
  const latestRunId = newestRunId(state.lines) ?? state.checkpointFold?.activeRunId ?? null;
  if (latestRunId === null) return false;
  for (let i = state.lines.length - 1; i >= 0; i -= 1) {
    const line = state.lines[i]!;
    if (line.type === "run.finished" && line.runId === latestRunId) return false;
    if (line.type === "run.started" && line.runId === latestRunId) return true;
  }
  return state.checkpointFold?.activeRunId === latestRunId;
}

function synthesizedCardActiveRunId(card: ThreadCard | null, newestSeq: number): string | null {
  if (card === null || card.fenced != null || newestSeq > card.appliedSeq) return null;
  if (card.activeRunId) return card.activeRunId;
  return card.status === "running" ? "card-active-run" : null;
}

function ownCardAffectsProjection(
  previous: ThreadCard | null,
  next: ThreadCard | null,
  state: Goat2ThreadState,
): boolean {
  if (previous === next) return false;
  if (!directCardOverlayEqual(previous, next)) return true;
  const prevEffective = resolveEffectiveCard(previous, state.checkpointCard);
  const nextEffective = resolveEffectiveCard(next, state.checkpointCard);
  if (!effectiveCardOverlayEqual(prevEffective, nextEffective)) return true;
  if (!logHasActiveRun(state)) {
    const newestSeq = stateNewestSeq(state);
    const prevRun = synthesizedCardActiveRunId(previous, newestSeq);
    const nextRun = synthesizedCardActiveRunId(next, newestSeq);
    if (prevRun !== nextRun) return true;
    if (nextRun !== null && previous?.activeRunStartedAt !== next?.activeRunStartedAt) return true;
  }
  return false;
}

/**
 * v1 `subscribeThread` over GOAT 2 `subscribe_thread`.
 *
 * Supports cursor-resuming reconnects, mandatory empty/content-less tail backfill, on-demand
 * `read_page` pagination capped at 600 lines, and 100ms `text_append` chunk coalescing.
 */
export function subscribeGoat2Thread(
  wire: Goat2Wire,
  input: OrchestrationV2SubscribeThreadInput,
  options?: SubscribeGoat2ThreadOptions,
): Stream.Stream<OrchestrationV2ThreadStreamItem, unknown> {
  return Stream.callback<OrchestrationV2ThreadStreamItem, unknown>(
    (queue) =>
      Effect.gen(function* () {
        const hello = yield* wire.hello;
        const envId = hello.environmentId;
        const owner = retiredOwners.get(envId);
        const retired = () => owner !== retiredOwners.get(envId);
        const target = wireThread(input.threadId, wire);
        const ephemeral = options?.ephemeral === true;
        const cursorStore = ephemeral
          ? createGoat2ThreadCursorStore(1)
          : (options?.cursorStore ?? defaultThreadCursorStore);
        const batchMs = Math.max(0, options?.textAppendBatchMs ?? TEXT_APPEND_BATCH_MS);
        const persistEveryMs = Math.max(
          0,
          options?.baselinePersistEveryMs ?? THREAD_BASELINE_PERSIST_EVERY_MS,
        );
        const loadCursorHook = ephemeral
          ? undefined
          : (options?.loadCursor ?? defaultThreadCursorPersistence?.loadCursor);
        const saveCursorHook = ephemeral
          ? undefined
          : (options?.saveCursor ?? defaultThreadCursorPersistence?.saveCursor);
        const loadBaselineHook = ephemeral
          ? undefined
          : (options?.loadBaseline ?? defaultThreadCursorPersistence?.loadBaseline);
        const saveBaselineHook = ephemeral
          ? undefined
          : (options?.saveBaseline ?? defaultThreadCursorPersistence?.saveBaseline);
        let lastChildCardsSnapshotAt = 0;
        let childCardsFlushTimer: ReturnType<typeof setTimeout> | null = null;
        const CHILD_CARD_SNAPSHOT_BATCH_MS = 150;
        const cancelChildCardsFlush = () => {
          if (childCardsFlushTimer !== null) {
            clearTimeout(childCardsFlushTimer);
            childCardsFlushTimer = null;
          }
        };
        const customProjectThread = options?.projectThread;
        const projectThread =
          customProjectThread !== undefined
            ? (nextState: Goat2ThreadState, _childCards?: ReadonlyArray<ThreadCard>) =>
                customProjectThread(nextState)
            : (nextState: Goat2ThreadState, childCards?: ReadonlyArray<ThreadCard>) =>
                projectGoat2Thread(nextState, {
                  environmentId: envId,
                  providerHandoff: getGoat2ProviderHandoff(wire),
                  resolveProviderCapabilities: (instanceId) =>
                    getGoat2ProviderCapabilities(wire, instanceId),
                  childCards: childCards ?? getGoat2ChildCards(wire, input.threadId),
                  threadCard: getGoat2ThreadCard(wire, input.threadId) ?? null,
                  resolveProviderDriver: (instanceId) =>
                    getGoat2ProvidersState(wire)?.entriesByInstanceId.get(instanceId)?.driver,
                });

        const saved =
          input.afterSequence !== undefined
            ? cursorStore.get(envId, input.threadId)
            : undefined;
        const savedValid =
          saved !== undefined &&
          saved.cursor !== null &&
          saved.state.threadId === input.threadId &&
          saved.state.cursor !== null &&
          threadCursorEquals(saved.state.cursor, saved.cursor);
        const canResume = savedValid && saved.lastSequence === input.afterSequence;
        // Reuse a warm in-memory cursorStore entry as a delta baseline when the caller's
        // afterSequence lagged behind (e.g. threadRetention eviction + older SQLite snapshot):
        // skips async disk loadBaseline and avoids an after: null full Pen replay while still
        // emitting an authoritative caught-up snapshot (`resumed = false`).
        const memoryBaseline =
          !canResume && savedValid && options?.initialState === undefined ? saved : undefined;
        let candidateBaseline: Goat2ThreadBaseline | undefined =
          memoryBaseline !== undefined
            ? { cursor: memoryBaseline.cursor, state: memoryBaseline.state }
            : options?.initialState;
        if (!canResume && candidateBaseline === undefined && loadBaselineHook !== undefined) {
          candidateBaseline = yield* Effect.tryPromise({
            try: async () => {
              const loaded = loadBaselineHook(envId, input.threadId);
              return (
                (isPromiseLike<Goat2ThreadBaseline | null | undefined>(loaded)
                  ? await loaded
                  : loaded) ?? undefined
              );
            },
            catch: () => undefined,
          }).pipe(Effect.orElseSucceed(() => undefined));
        }
        let persistedCursor: ThreadCursor | null = null;
        if (
          !canResume &&
          memoryBaseline === undefined &&
          candidateBaseline !== undefined &&
          loadCursorHook !== undefined
        ) {
          persistedCursor = yield* Effect.tryPromise({
            try: async () => {
              const loaded = loadCursorHook(envId, input.threadId);
              return (isPromiseLike<ThreadCursor | null | undefined>(loaded) ? await loaded : loaded) ?? null;
            },
            catch: () => null,
          }).pipe(Effect.orElseSucceed(() => null));
        }
        const restoredBaseline =
          !canResume &&
          candidateBaseline !== undefined &&
          candidateBaseline.state.threadId === input.threadId &&
          candidateBaseline.state.cursor !== null &&
          threadCursorEquals(candidateBaseline.state.cursor, candidateBaseline.cursor) &&
          (persistedCursor === null || threadCursorEquals(persistedCursor, candidateBaseline.cursor))
            ? candidateBaseline
            : undefined;

        let state: Goat2ThreadState = canResume
          ? saved.state
          : restoredBaseline !== undefined
            ? restoredBaseline.state
            : emptyThreadState(input.threadId);
        let sequence = canResume
          ? saved.lastSequence
          : memoryBaseline !== undefined
            ? Math.max(
                memoryBaseline.lastSequence,
                input.afterSequence !== undefined &&
                  Number.isSafeInteger(input.afterSequence) &&
                  input.afterSequence >= 0
                  ? input.afterSequence
                  : 0,
              )
            : 0;
        let resumed = canResume;
        let replayChanged = false;
        let live = false;
        let closed = false;
        let stoppedByDelete = false;
        let generation = 0;
        let activeLoadId: number | null = null;
        let nextLoadId = 0;
        let lastPersistedCursor: ThreadCursor | null | undefined = undefined;
        let lastProjectedOwnCard: ThreadCard | null = canResume
          ? (saved.lastProjectedOwnCard ?? null)
          : null;
        let pendingPersist: { cursor: ThreadCursor; baselineState?: Goat2ThreadState } | null = null;
        let pendingReplayLines: LogLine[] = [];
        const dirtyTextItemIds = new Set<string>();
        let textFlushTimer: ReturnType<typeof setTimeout> | null = null;

        const recordTurnItemAttachments = (item: TurnItem) => {
          if (!isKnownTurnItem(item)) return;
          if (
            (item.type === "user_message" || item.type === "assistant_message") &&
            item.attachments !== undefined
          ) {
            for (const att of item.attachments) {
              recordGoat2AttachmentThread(wire, att.id, input.threadId);
            }
          } else if (item.type === "screen_cell") {
            for (const img of item.images) {
              recordGoat2AttachmentThread(wire, img.attachmentId, input.threadId);
            }
          } else if (item.type === "dynamic_tool") {
            const output =
              item.output ?? (item.outputOmitted === true ? item.outputMeta : undefined);
            const itemWithOutput = output === item.output ? item : { ...item, output };
            const htmlRender = htmlRenderFromToolItem(itemWithOutput);
            if (htmlRender !== undefined) {
              recordGoat2AttachmentThread(wire, htmlRender.attachmentId, input.threadId);
            }
            const mcpApp = mcpAppFromToolItem(itemWithOutput);
            if (mcpApp !== undefined) {
              recordGoat2AttachmentThread(wire, mcpApp.attachmentId, input.threadId);
            }
            for (const block of toolOutputImageBlocks(output)) {
              if (
                typeof block === "object" &&
                block !== null &&
                !Array.isArray(block) &&
                typeof (block as Record<string, unknown>)["attachmentId"] === "string"
              ) {
                const attachmentId = (
                  (block as Record<string, unknown>)["attachmentId"] as string
                ).trim();
                if (attachmentId.length > 0) {
                  recordGoat2AttachmentThread(wire, attachmentId, input.threadId);
                }
              }
            }
          }
        };

        const syncStateAttachments = (nextState: Goat2ThreadState) => {
          for (const line of nextState.lines) {
            if (line.type === "input.accepted" && line.attachments !== undefined) {
              for (const att of line.attachments) {
                recordGoat2AttachmentThread(wire, att.id, input.threadId);
              }
            } else if (line.type === "item.completed") {
              recordTurnItemAttachments(line.item);
            }
          }
          for (const runningItem of Object.values(nextState.running)) {
            recordTurnItemAttachments(runningItem);
          }
        };
        let initialSyncedLines: Goat2ThreadState["lines"] | null = null;
        let initialSyncedRunning: Goat2ThreadState["running"] | null = null;
        if (state.lines.length > 0 || Object.keys(state.running).length > 0) {
          syncStateAttachments(state);
          initialSyncedLines = state.lines;
          initialSyncedRunning = state.running;
        }
        const streamCache = createIncrementalThreadStreamCache(input.threadId);
        // Bot threads, as read by the latest full projection: live assistant text of a run that already delivered its
        // result is turn-closing chatter the projection leaves out, so the direct item events leave it out too.
        let botThread = false;
        const hidesBotAssistantText = (runId: string | null) =>
          botThread && runId !== null && goat2PostResultRunIds(state.lines, state.checkpointFold, state.resultWatermarkSeed).has(runId);

        const next = () => ++sequence;
        const emit = (item: OrchestrationV2ThreadStreamItem) => {
          if (!closed) Queue.offerUnsafe(queue, item);
        };
        // The projection reads the host's provider handoff flag and capabilities when it is made.
        // A thread opened before the providers frame arrived would keep a provider lock until the
        // thread itself changes; project again when what the switch decision reads changes.
        // A resumed stream keeps the client's retained snapshot, whose key the cursor entry holds.
        let projectedSwitchKey = canResume
          ? (saved.providerSwitchKey ?? "unknown")
          : goat2ProviderSwitchKey(wire);
        const stopProvidersListen = onGoat2ProvidersStateChange(wire, () => {
          if (!live || closed) return;
          if (goat2ProviderSwitchKey(wire) === projectedSwitchKey) return;
          emit(emitSnapshot());
          saveCursor();
        });
        yield* Effect.addFinalizer(() => Effect.sync(stopProvidersListen));
        const flushChildCardsSnapshot = () => {
          cancelChildCardsFlush();
          if (!live || closed) return;
          lastChildCardsSnapshotAt = Date.now();
          flushPendingText();
          emit(emitSnapshot());
          saveCursor();
        };
        const stopChildCardsListen = onGoat2ChildCardsChange(wire, input.threadId, () => {
          if (!live || closed) return;
          const now = Date.now();
          const elapsed = now - lastChildCardsSnapshotAt;
          if (lastChildCardsSnapshotAt === 0 || elapsed >= CHILD_CARD_SNAPSHOT_BATCH_MS) {
            flushChildCardsSnapshot();
            return;
          }
          if (childCardsFlushTimer === null) {
            childCardsFlushTimer = setTimeout(
              flushChildCardsSnapshot,
              Math.max(1, CHILD_CARD_SNAPSHOT_BATCH_MS - elapsed),
            );
          }
        });
        yield* Effect.addFinalizer(() =>
          Effect.sync(() => {
            cancelChildCardsFlush();
            stopChildCardsListen();
          }),
        );
        // Keep the thread's own latest card synced on card_changed only when an overlay or
        // card-ahead-of-log activeRunId actually changes the projection (routine appliedSeq /
        // excerpt churn while a run is already active in the log must not trigger O(N) snapshots).
        const stopOwnCardListen = onGoat2ThreadCardChange(wire, input.threadId, () => {
          if (!live || closed) return;
          const nextCard = getGoat2ThreadCard(wire, input.threadId) ?? null;
          if (!ownCardAffectsProjection(lastProjectedOwnCard, nextCard, state)) return;
          flushPendingText();
          emit(emitSnapshot());
          saveCursor();
        });
        yield* Effect.addFinalizer(() => Effect.sync(stopOwnCardListen));
        const flushPendingReplayLines = () => {
          if (pendingReplayLines.length === 0) return;
          const batch = pendingReplayLines;
          pendingReplayLines = [];
          const prev = state;
          state = applyThreadEvents(state, input.threadId, batch);
          if (state !== prev && resumed) replayChanged = true;
        };
        const writePersistedCursorAndBaseline = (
          cursor: ThreadCursor | null,
          baselineState?: Goat2ThreadState,
        ) => {
          if (retired()) return;
          if (saveCursorHook === undefined && saveBaselineHook === undefined) return;
          if (lastPersistedCursor !== undefined && threadCursorEquals(lastPersistedCursor, cursor)) return;
          lastPersistedCursor = cursor;
          if (saveCursorHook !== undefined) {
            try {
              const result = saveCursorHook(envId, input.threadId, cursor);
              if (isPromiseLike<void>(result)) {
                void Promise.resolve(result).catch(() => undefined);
              }
            } catch {
              // Best-effort persistence: never fail the live thread stream.
            }
          }
          if (saveBaselineHook !== undefined) {
            try {
              const baseline: Goat2ThreadBaseline | null =
                cursor !== null && baselineState !== undefined ? { cursor, state: baselineState } : null;
              const result = saveBaselineHook(envId, input.threadId, baseline);
              if (isPromiseLike<void>(result)) {
                void Promise.resolve(result).catch(() => undefined);
              }
            } catch {
              // Best-effort persistence: never fail the live thread stream.
            }
          }
        };
        const persistThrottle =
          persistEveryMs > 0 && (saveCursorHook !== undefined || saveBaselineHook !== undefined)
            ? makePersistThrottle(() => {
                if (pendingPersist === null) return;
                const nextPersist = pendingPersist;
                pendingPersist = null;
                writePersistedCursorAndBaseline(nextPersist.cursor, nextPersist.baselineState);
              }, persistEveryMs)
            : null;
        yield* Effect.addFinalizer(() =>
          Effect.sync(() => {
            persistThrottle?.close();
          }),
        );
        const persistCursorIfChanged = (cursor: ThreadCursor | null, baselineState?: Goat2ThreadState) => {
          if (saveCursorHook === undefined && saveBaselineHook === undefined) return;
          if (cursor === null) {
            pendingPersist = null;
            persistThrottle?.close();
            writePersistedCursorAndBaseline(null);
            return;
          }
          if (lastPersistedCursor !== undefined && threadCursorEquals(lastPersistedCursor, cursor)) return;
          if (persistThrottle === null) {
            writePersistedCursorAndBaseline(cursor, baselineState);
            return;
          }
          pendingPersist =
            baselineState !== undefined ? { cursor, baselineState } : { cursor };
          persistThrottle.request();
        };
        const saveCursor = () => {
          if (retired()) return;
          if (ephemeral) return;
          if (state.cursor !== null) {
            cursorStore.set(envId, input.threadId, {
              cursor: state.cursor,
              state,
              lastSequence: sequence,
              providerSwitchKey: projectedSwitchKey,
              lastProjectedOwnCard,
            });
            persistCursorIfChanged(state.cursor, state);
          }
        };
        const cancelTextFlush = () => {
          if (textFlushTimer !== null) {
            clearTimeout(textFlushTimer);
            textFlushTimer = null;
          }
          dirtyTextItemIds.clear();
        };
        const syncThreadRegistry = (
          nextState: Goat2ThreadState,
          projection: OrchestrationV2ThreadProjection,
          childCards?: ReadonlyArray<ThreadCard>,
        ) => {
          if (!ephemeral) notifyRecovery(wire, input.threadId, nextState);
          const lastSeq = nextState.lines[nextState.lines.length - 1]?.seq ?? nextState.cursor?.seq;
          if (lastSeq !== undefined && lastSeq > 0) recordGoat2ThreadSeq(wire, input.threadId, lastSeq);
          // S5c-C2: a refused bot run and what each reply ran on, for the phone's model dock and reply captions.
          recordGoat2BotModelPolicyLines(wire, input.threadId, nextState.lines);
          const queuedIds = deriveGoat2PendingQueueIds(nextState);
          if (nextState.checkpointFold) {
            for (const req of nextState.checkpointFold.openRequests) {
              recordGoat2OpenRequest(wire, input.threadId, req);
            }
          }
          for (const line of nextState.lines) {
            if (line.type === "input.accepted" && line.attachments !== undefined) {
              for (const att of line.attachments) {
                recordGoat2AttachmentThread(wire, att.id, input.threadId);
              }
            } else if (line.type === "request.opened") {
              recordGoat2OpenRequest(wire, input.threadId, line);
            } else if (line.type === "request.resolved") {
              clearGoat2OpenRequest(wire, input.threadId, line.requestId);
            } else if (line.type === "item.completed" && isKnownTurnItem(line.item)) {
              recordTurnItemAttachments(line.item);
              if (line.item.type === "subagent") {
                recordGoat2Subagent(wire, input.threadId, {
                  subagentId: line.item.subagentId,
                  origin: line.item.origin === "provider_native" ? "provider_native" : "app_owned",
                  driver: line.item.driver,
                  childThreadId: line.item.childThreadId,
                  runId: line.item.runId ?? line.runId,
                });
              }
            }
          }
          for (const runningItem of Object.values(nextState.running)) {
            recordTurnItemAttachments(runningItem);
          }
          const childCardsByScopedId = new Map(
            (childCards ?? getGoat2ChildCards(wire, input.threadId)).map((card) => [
              card.machine ? encodeRemoteMachineThreadId(card.machine.nodeId, card.id) : card.id,
              card,
            ]),
          );
          for (const sub of projection.subagents) {
            const childCard = sub.childThreadId !== null ? childCardsByScopedId.get(sub.childThreadId) : undefined;
            recordGoat2Subagent(wire, input.threadId, {
              subagentId: sub.id,
              origin: sub.origin,
              driver: sub.driver,
              childThreadId: sub.childThreadId,
              runId: sub.runId,
              active:
                sub.status === "pending" ||
                sub.status === "running" ||
                sub.status === "waiting",
              title: sub.title,
              ...(childCard !== undefined ? { childActiveRunId: childCard.activeRunId ?? null } : {}),
            });
          }
          recordGoat2ThreadQueue(wire, input.threadId, queuedIds);
          for (const cp of projection.checkpoints) {
            if (cp.appRunOrdinal !== null) {
              recordGoat2CheckpointTurn(wire, input.threadId, cp.id, cp.appRunOrdinal);
            }
          }
          for (const msg of projection.messages) {
            for (const att of msg.attachments) {
              recordGoat2AttachmentThread(wire, att.id, input.threadId);
            }
          }
        };
        const syncProjectionCache = (
          projection: OrchestrationV2ThreadProjection,
          childCards?: ReadonlyArray<ThreadCard>,
        ) => {
          botThread = isGoat2BotThreadProjection(projection);
          streamCache.sync(state, projection);
          syncThreadRegistry(state, projection, childCards);
        };
        const emitSnapshot = (): OrchestrationV2ThreadStreamItem => {
          cancelChildCardsFlush();
          const more = hasEarlierThreadHistory(state);
          const beforeSeq = earlierHistoryBeforeSeq(state);
          projectedSwitchKey = goat2ProviderSwitchKey(wire);
          lastProjectedOwnCard = getGoat2ThreadCard(wire, input.threadId) ?? null;
          const childCards = getGoat2ChildCards(wire, input.threadId);
          const projection = projectThread(state, childCards);
          syncProjectionCache(projection, childCards);
          return {
            kind: "snapshot",
            snapshotSequence: next(),
            projection,
            hasMoreHistory: more,
            historyCursor: more && beforeSeq !== null ? `goat2:before:${beforeSeq}` : null,
            ...(state.expanded === true ? { historyExpanded: true } : {}),
          };
        };
        const emitDirectItemEvents = (
          threadId: ThreadId,
          item: OrchestrationV2TurnItem,
          message?: OrchestrationV2ConversationMessage,
        ) => {
          const itemSeq = next();
          emit({ kind: "event", sequence: itemSeq, event: makeTurnItemEvent(itemSeq, threadId, item) });
          if (message !== undefined) {
            const msgSeq = next();
            emit({ kind: "event", sequence: msgSeq, event: makeMessageEvent(msgSeq, threadId, message) });
          }
        };
        const flushPendingText = () => {
          if (textFlushTimer !== null) {
            clearTimeout(textFlushTimer);
            textFlushTimer = null;
          }
          if (closed || !live || dirtyTextItemIds.size === 0) {
            dirtyTextItemIds.clear();
            return;
          }
          const dirtySet = new Set(dirtyTextItemIds);
          dirtyTextItemIds.clear();
          if (!streamCache.isInitialized()) {
            syncProjectionCache(projectThread(state));
          }
          const isHeldBotStream = (id: string): boolean => {
            if (!botThread) return false;
            const runningItem = state.running[id];
            if (runningItem !== undefined) {
              return (
                isKnownTurnItem(runningItem) &&
                runningItem.type === "assistant_message" &&
                couldBeBotNoReplyPlaceholderPrefix(state.streaming[id] ?? runningItem.text)
              );
            }
            const kind = state.streamKinds[id] ?? "assistant_text";
            const text = state.streaming[id];
            return kind === "assistant_text" && text !== undefined && couldBeBotNoReplyPlaceholderPrefix(text);
          };
          if (botThread) {
            for (const id of [...dirtySet]) {
              if (isHeldBotStream(id)) dirtySet.delete(id);
            }
          }
          if (dirtySet.size === 0) {
            saveCursor();
            return;
          }
          for (const entry of streamCache.flushDirty(state, dirtySet, isHeldBotStream)) {
            if (
              entry.item.type === "assistant_message" &&
              (hidesBotAssistantText(entry.item.runId) ||
                (botThread && couldBeBotNoReplyPlaceholderPrefix(entry.item.text)))
            ) {
              continue;
            }
            emitDirectItemEvents(streamCache.getThreadId(), entry.item, entry.message);
          }
          saveCursor();
        };
        const scheduleTextFlush = () => {
          if (textFlushTimer !== null || closed) return;
          textFlushTimer = setTimeout(() => {
            textFlushTimer = null;
            flushPendingText();
          }, batchMs);
        };

        const controller: ActiveThreadController = {
          getState: () => state,
          getProjection: () => projectThread(state),
          isClosed: () => closed,
          isLive: () => live,
          isInFlight: () => activeLoadId !== null,
          beginPageLoad: () => {
            if (closed || activeLoadId !== null) return null;
            const loadId = ++nextLoadId;
            activeLoadId = loadId;
            return { generation, loadId };
          },
          endPageLoad: (loadId) => {
            if (activeLoadId === loadId) activeLoadId = null;
          },
          applyLoadedPage: (expectedGen, frame, beforeSeq) => {
            if (closed || !live || generation !== expectedGen) return false;
            flushPendingText();
            state = applyThreadPage(state, frame, { expand: true, ...(beforeSeq !== undefined ? { beforeSeq } : {}) });
            emit(emitSnapshot());
            saveCursor();
            return true;
          },
          applyLoadedBackfill: (expectedGen, frame) => {
            if (closed || !live || generation !== expectedGen) return false;
            flushPendingText();
            state = applyHistoryBackfill(state, frame);
            emit(emitSnapshot());
            saveCursor();
            return true;
          },
        };

        yield* Effect.acquireRelease(
          Effect.sync(() => {
            if (ephemeral) return;
            registerActiveController(wire, input.threadId, controller);
            const key = liveThreadKey(envId, input.threadId);
            liveThreadSubscriptions.set(key, (liveThreadSubscriptions.get(key) ?? 0) + 1);
          }),
          () => Effect.sync(() => {
            closed = true;
            generation += 1;
            activeLoadId = null;
            pendingReplayLines = [];
            cancelTextFlush();
            if (ephemeral) return;
            unregisterActiveController(wire, input.threadId, controller);
            // Another live subscription of the thread may still hold it: its state stays the answer.
            notifyRecovery(wire, input.threadId, activeThreadControllers.get(wire)?.get(input.threadId)?.getState() ?? null);
            const key = liveThreadKey(envId, input.threadId);
            const count = (liveThreadSubscriptions.get(key) ?? 1) - 1;
            if (count > 0) liveThreadSubscriptions.set(key, count);
            else liveThreadSubscriptions.delete(key);
          }),
        );

        const backfillPage = (before: number, fatalIfEmpty: boolean): Effect.Effect<void, unknown> =>
          wire.read({
            type: "read_page",
            ...target,
            before,
            limit: DEFAULT_THREAD_PAGE_LIMIT,
          }).pipe(
            Effect.flatMap((page): Effect.Effect<void, unknown> => {
              if (page.type !== "page") {
                return fatalIfEmpty
                  ? Effect.fail(
                      new OrchestrationV2GetThreadProjectionError({
                        threadId: input.threadId,
                        message: `Expected page frame, received ${page.type}`,
                      }),
                    )
                  : Effect.void;
              }
              const scopedPage = pageForThread(page, input.threadId);
              if (!scopedPage) return Effect.fail(new Goat2WireError({ message: "Page belongs to another thread or machine" }));
              state = applyThreadPage(state, scopedPage, { beforeSeq: before });
              return Effect.void;
            }),
            Effect.catch((error): Effect.Effect<void, unknown> => {
              if (error instanceof OrchestrationV2GetThreadProjectionError) {
                return Effect.fail(error);
              }
              if (fatalIfEmpty && !hasVisibleTimelineContent(state)) {
                return Effect.fail(
                  new OrchestrationV2GetThreadProjectionError({
                    threadId: input.threadId,
                    message:
                      error instanceof Goat2ReadError ||
                      error instanceof Goat2WireClosedError ||
                      error instanceof Goat2WireError
                        ? readErrorMessage(error, "Could not load thread history.")
                        : "Could not load thread history.",
                    cause: error,
                  }),
                );
              }
              if (error instanceof Goat2ReadError) return Effect.void;
              return Effect.fail(error);
            }),
          );

        const processFrame = (incoming: HostFrame): Effect.Effect<void, unknown> =>
          Effect.gen(function* () {
            if (closed) return;
            if ("threadId" in incoming) {
              const machine = "machine" in incoming ? incoming.machine : undefined;
              if (incoming.threadId !== target.threadId || machine?.nodeId !== target.machine?.nodeId) return;
            }
            const frame = "threadId" in incoming ? { ...incoming, threadId: input.threadId } as HostFrame : incoming;

            switch (frame.type) {
              case "thread_reset": {
                cancelTextFlush();
                setGoat2PromptSuggestion(envId, input.threadId, null);
                pendingReplayLines = [];
                streamCache.reset();
                lastProjectedOwnCard = null;
                generation += 1;
                activeLoadId = null;
                if (frame.reason === "thread_missing") {
                  if (!retired()) cursorStore.delete(envId, input.threadId);
                  persistCursorIfChanged(null);
                  if (live) {
                    const seq = next();
                    const event = makeDeletedEvent(seq, projectThread(state));
                    emit({ kind: "event", sequence: seq, event });
                    stoppedByDelete = true;
                    closed = true;
                    return yield* Effect.interrupt;
                  }
                  return yield* Effect.fail(
                    new OrchestrationV2GetThreadProjectionError({
                      threadId: input.threadId,
                      message: "Thread not found",
                    }),
                  );
                }
                state = applyThreadReset(state, frame);
                persistCursorIfChanged(null);
                resumed = false;
                replayChanged = false;
                live = false;
                return;
              }

              case "thread_caught_up": {
                const clearedOverlayWithoutCard =
                  frame.card === undefined &&
                  (state.checkpointCard?.startHold !== undefined ||
                    state.checkpointCard?.runStop !== undefined ||
                    lastProjectedOwnCard?.startHold !== undefined ||
                    lastProjectedOwnCard?.runStop !== undefined);
                const cardChanged =
                  clearedOverlayWithoutCard ||
                  (frame.card !== undefined &&
                    !threadCardOverlayEqual(state.checkpointCard, frame.card));
                if (live) {
                  flushPendingText();
                  const prevGap = state.replayGap ?? null;
                  state = applyThreadCaughtUp(state, frame);
                  const nextGap = state.replayGap ?? null;
                  const gapChanged =
                    prevGap?.fromSeq !== nextGap?.fromSeq ||
                    prevGap?.toSeq !== nextGap?.toSeq ||
                    prevGap?.omittedCount !== nextGap?.omittedCount;
                  if (cardChanged || gapChanged) {
                    emit(emitSnapshot());
                  }
                  saveCursor();
                  return;
                }
                flushPendingReplayLines();
                state = applyThreadCaughtUp(state, frame);
                if (resumed && cardChanged) {
                  replayChanged = true;
                }
                const needsEmptyBackfill = state.lines.length === 0 && frame.cursor.seq > 0;
                const firstLine = state.lines[0];
                const needsVisibleBackfill =
                  firstLine !== undefined && !hasVisibleTimelineContent(state) && firstLine.seq > 1;

                if (resumed && !needsEmptyBackfill && !needsVisibleBackfill) {
                  live = true;
                  // Also when the providers state changed since the retained snapshot was made,
                  // including a providers frame that arrived during the replay.
                  const switchKey = goat2ProviderSwitchKey(wire);
                  const liveOwnCard = getGoat2ThreadCard(wire, input.threadId) ?? null;
                  // On a fresh wire reconnect, subscribe_thread can catch up before subscribe_cards
                  // populates threadRegistry (`liveOwnCard === null`). Diff against `frame.card`
                  // instead of `null` so an unchanged thread does not emit two spurious snapshots
                  // (now with `threadCard: null`, then again when `card_changed` arrives).
                  const effectiveResumedCard = liveOwnCard ?? frame.card ?? null;
                  if (
                    replayChanged ||
                    (switchKey !== "unloaded" && switchKey !== projectedSwitchKey) ||
                    (effectiveResumedCard !== null &&
                      ownCardAffectsProjection(lastProjectedOwnCard, effectiveResumedCard, state))
                  ) {
                    emit(emitSnapshot());
                  } else if (
                    state.lines !== initialSyncedLines ||
                    state.running !== initialSyncedRunning
                  ) {
                    syncStateAttachments(state);
                  }
                  emit({ kind: "synchronized" });
                  saveCursor();
                  return;
                }

                if (needsEmptyBackfill) {
                  yield* backfillPage(frame.cursor.seq + 1, true);
                } else if (needsVisibleBackfill && firstLine !== undefined) {
                  yield* backfillPage(firstLine.seq, true);
                } else if (firstLine !== undefined && firstLine.seq > 1 && input.acceptBoundedSnapshot !== true) {
                  yield* backfillPage(firstLine.seq, false);
                }

                if (closed) return;
                live = true;
                resumed = false;
                replayChanged = false;
                emit(emitSnapshot());
                emit({ kind: "synchronized" });
                saveCursor();
                return;
              }

              case "item_started": {
                if (live) flushPendingText();
                else flushPendingReplayLines();
                const prev = state;
                state = applyItemStarted(state, frame);
                if (state === prev) return;
                if (!live) {
                  if (resumed) replayChanged = true;
                  return;
                }
                recordTurnItemAttachments(frame.item);
                if (
                  isKnownTurnItem(frame.item) &&
                  (frame.item.type === "subagent" || frame.item.type === "screen_cell")
                ) {
                  emit(emitSnapshot());
                  saveCursor();
                  return;
                }
                if (
                  isKnownTurnItem(frame.item) &&
                  frame.item.type === "assistant_message" &&
                  (hidesBotAssistantText(frame.item.runId) ||
                    (botThread && couldBeBotNoReplyPlaceholderPrefix(state.streaming[frame.item.id] ?? frame.item.text)))
                ) {
                  saveCursor();
                  return;
                }
                if (options?.projectThread === undefined && streamCache.isInitialized()) {
                  const entry = streamCache.projectItemStarted(state, frame.item);
                  if (entry !== null) {
                    emitDirectItemEvents(streamCache.getThreadId(), entry.item, entry.message);
                    saveCursor();
                    return;
                  }
                  // Item kinds the direct cache cannot project (e.g. workspace_preparation errors,
                  // screen cells) fall through to the full projection.
                }
                const projection = projectThread(state);
                syncProjectionCache(projection);
                const item = findProjectedItem(projection.turnItems, frame.item.id, frame.item.runId);
                if (item !== undefined) {
                  const message =
                    item.type === "assistant_message"
                      ? findProjectedMessage(projection.messages, item)
                      : undefined;
                  emitDirectItemEvents(projection.thread.id, item, message);
                  saveCursor();
                }
                return;
              }

              case "text_append": {
                if (!live) flushPendingReplayLines();
                const res = applyTextAppend(state, frame);
                state = res.state;
                if (res.needsResync) {
                  yield* wire
                    .send({ type: "resync_item", subId: frame.subId, itemId: frame.itemId })
                    .pipe(Effect.catch(() => Effect.void));
                  return;
                }
                if (!res.changed) return;
                if (!live) {
                  if (resumed) replayChanged = true;
                  return;
                }
                dirtyTextItemIds.add(frame.itemId);
                scheduleTextFlush();
                return;
              }

              case "thread_event": {
                const line = frame.line;
                if (!live) {
                  pendingReplayLines.push(line);
                  return;
                }
                if (line.type === "item.completed") {
                  dirtyTextItemIds.delete(line.item.id);
                  if (dirtyTextItemIds.size > 0) flushPendingText();
                  else if (textFlushTimer !== null) {
                    clearTimeout(textFlushTimer);
                    textFlushTimer = null;
                  }
                } else {
                  flushPendingText();
                }
                const prev = state;
                state = applyThreadEvent(state, frame);
                if (state === prev) return;
                if (line.type === "item.completed") {
                  if (
                    !isKnownTurnItem(line.item) ||
                    line.item.type === "workspace_preparation"
                  ) {
                    streamCache.deleteItem(line.item.id);
                    saveCursor();
                    return;
                  }
                  recordTurnItemAttachments(line.item);
                  if (
                    line.item.type === "user_message" ||
                    line.item.type === "approval_request" ||
                    line.item.type === "user_input_request" ||
                    line.item.type === "subagent" ||
                    line.item.type === "screen_cell"
                  ) {
                    emit(emitSnapshot());
                    saveCursor();
                    return;
                  }
                  if (
                    line.item.type === "assistant_message" &&
                    (hidesBotAssistantText(line.runId) || (botThread && isBotNoReplyPlaceholder(line.item.text)))
                  ) {
                    // Turn-closing chatter after the run's delivered result or a whole-reply placeholder ("NO_REPLY",
                    // "No response."): the projection leaves it out, and a snapshot also drops any live copy a client holds.
                    streamCache.deleteItem(line.item.id);
                    emit(emitSnapshot());
                    saveCursor();
                    return;
                  }
                  if (options?.projectThread === undefined && streamCache.isInitialized()) {
                    const entry = streamCache.projectItemCompleted(state, line.runId, line.item);
                    if (entry !== null) {
                      emitDirectItemEvents(streamCache.getThreadId(), entry.item, entry.message);
                      saveCursor();
                      return;
                    }
                  }
                  streamCache.deleteItem(line.item.id);
                  const projection = projectThread(state);
                  syncProjectionCache(projection);
                  const item = findProjectedItem(projection.turnItems, line.item.id, line.runId);
                  if (item !== undefined) {
                    const message =
                      item.type === "assistant_message"
                        ? findProjectedMessage(projection.messages, item)
                        : undefined;
                    emitDirectItemEvents(projection.thread.id, item, message);
                  }
                  saveCursor();
                  return;
                }
                emit(emitSnapshot());
                saveCursor();
                return;
              }

              case "thread_event_batch": {
                if (frame.lines.length === 0) return;
                if (!live) {
                  for (const line of frame.lines) pendingReplayLines.push(line);
                  return;
                }
                flushPendingText();
                const prev = state;
                state = applyThreadEvents(state, input.threadId, frame.lines);
                if (state === prev) return;
                for (const line of frame.lines) {
                  if (line.type === "item.completed") streamCache.deleteItem(line.item.id);
                }
                emit(emitSnapshot());
                saveCursor();
                return;
              }

              case "thread_usage": {
                state = applyThreadUsage(state, frame);
                if (!live) {
                  if (resumed) replayChanged = true;
                  return;
                }
                if (options?.projectThread === undefined && streamCache.isInitialized()) {
                  const updatedProviderThread = streamCache.projectThreadUsage(state);
                  if (updatedProviderThread !== null) {
                    const seq = next();
                    emit({
                      kind: "event",
                      sequence: seq,
                      event: makeProviderThreadEvent(
                        seq,
                        streamCache.getThreadId(),
                        updatedProviderThread,
                      ),
                    });
                    saveCursor();
                    return;
                  }
                }
                flushPendingText();
                emit(emitSnapshot());
                saveCursor();
                return;
              }

              // Live only: the composer reads it from the suggestion store, never from the projection.
              case "prompt_suggestion": {
                setGoat2PromptSuggestion(envId, input.threadId, frame.suggestion);
                return;
              }

              default:
                return;
            }
          });

        // NEVER send a persisted cursor on cold start without a matching baseline state:
        // a real host replays only deltas after `after`, which would truncate thread history.
        const subscribeAfter = canResume
          ? saved.cursor
          : restoredBaseline !== undefined
            ? restoredBaseline.cursor
            : null;
        const upstream = wire
          .subscribe({
            type: "subscribe_thread",
            ...target,
            after: subscribeAfter,
            acceptBatches: true,
            ...(subscribeAfter !== null ? { allowReplayGap: true } : {}),
            ...(input.acceptBoundedSnapshot === true ? { compactWindow: true } : {}),
          })
          .pipe(
            Stream.mapError((error) =>
              error instanceof Goat2SubscriptionError
                ? new OrchestrationV2GetThreadProjectionError({
                    threadId: input.threadId,
                    message: error.message,
                    cause: error,
                  })
                : error,
            ),
          );

        yield* Stream.runForEach(upstream, processFrame).pipe(
          Effect.onExit((exit) =>
            Effect.sync(() => {
              if (stoppedByDelete) {
                Queue.endUnsafe(queue);
                return;
              }
              if (closed) return;
              if (Exit.isFailure(exit)) {
                cancelTextFlush();
                Queue.failCauseUnsafe(queue, exit.cause);
              } else {
                flushPendingText();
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

/**
 * v1 `getThreadProjection` over GOAT 2: serves the live active thread controller's current
 * projection immediately when subscribed, or takes one snapshot from `subscribeGoat2Thread`.
 */
export function getGoat2ThreadProjection(
  wire: Goat2Wire,
  input: OrchestrationV2GetThreadProjectionInput,
): Effect.Effect<OrchestrationV2ThreadProjection, unknown> {
  return Effect.suspend(() => {
    const controller = activeThreadControllers.get(wire)?.get(input.threadId);
    if (controller !== undefined && !controller.isClosed() && controller.isLive()) {
      return Effect.sync(() => controller.getProjection());
    }
    return subscribeGoat2Thread(wire, { threadId: input.threadId }, { ephemeral: true }).pipe(
      Stream.filter(
        (item): item is Extract<OrchestrationV2ThreadStreamItem, { readonly kind: "snapshot" }> =>
          item.kind === "snapshot",
      ),
      Stream.take(1),
      Stream.runHead,
      Effect.flatMap((head) =>
        Option.isSome(head)
          ? Effect.succeed(head.value.projection)
          : Effect.fail(
              new OrchestrationV2GetThreadProjectionError({
                threadId: input.threadId,
                message: "Thread projection stream ended before snapshot",
              }),
            ),
      ),
    );
  });
}
