import {
  cachedThreadState,
  hasMissingPendingRequestCard,
  statusWithoutLiveData,
} from "./threadPendingRequestCache.ts";
import {
  isOrchestrationV2WorkActive,
  ORCHESTRATION_V2_WS_METHODS,
  type EnvironmentId as EnvironmentIdType,
  type OrchestrationV2ThreadDetailSnapshot,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ResolvedThreadStreamItem,
  type ThreadId as ThreadIdType,
} from "@goat2/contracts";
import { pendingBackgroundTurnItems } from "@goat2/shared/orchestrationV2PendingBackgroundWork";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Scope from "effect/Scope";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Ref from "effect/Ref";
import * as Result from "effect/Result";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";
import * as SubscriptionRef from "effect/SubscriptionRef";
import { HttpClient } from "effect/http";
import { Atom } from "effect/reactivity";

import * as RemoteEnvironmentAuthorization from "../authorization/service.ts";
import * as EnvironmentRegistry from "../connection/registry.ts";
import { connectionProjectionPhase } from "../connection/model.ts";
import * as EnvironmentSupervisor from "../connection/supervisor.ts";
import * as ConnectionWakeups from "../connection/wakeups.ts";
import * as Persistence from "../platform/persistence.ts";
import { runCachePersistence } from "./cachePersistence.ts";
import * as ManagedRelay from "../relay/managedRelay.ts";
import { request, subscribeThreadItems } from "../rpc/client.ts";
import { parseThreadKey, threadKey } from "./entities.ts";
import {
  completesThreadCatchUp,
  foldThreadStreamBatch,
  isDurableThreadStreamItem,
  prepareThreadStreamBatch,
  splitColdSnapshotCatchUp,
  type ThreadStreamEventItem,
} from "./threadStreamBatch.ts";
import { createThreadResumeRetention } from "./threadRetention.ts";
import { notifyThreadDeleted, threadStateChanges } from "./threadStateAtoms.ts";
import * as ThreadHistoryController from "./threadHistoryController.ts";
import { fetchEnvironmentThreadHistoryPage } from "./threadHistoryHttp.ts";
import {
  startsTurn,
  applyHistoryPageMeta,
  clearActiveHistoryLoading,
  EMPTY_THREAD_HISTORY_META,
  isActiveHistoryRequestCursor,
  mergeOlderHistoryIntoProjection,
  mergeOlderSubagentsIntoProjection,
  type ThreadHistoryMeta,
} from "./threadHistoryMerge.ts";
import * as ThreadSnapshotLoader from "./threadSnapshotHttp.ts";
import {
  historyMetaFromCachedSnapshot,
  settleTurnItems,
  shouldPersistThread,
  snapshotToPersist,
} from "./threadStateSnapshots.ts";
import * as StreamDiagnostics from "./threadStreamDiagnostics.ts";
import { makeThreadRequestsResolvedAnnouncer } from "./threadRequests.ts";
import { EMPTY_ENVIRONMENT_THREAD_STATE, type EnvironmentThreadState } from "./threadState.ts";
import { makeThreadSubscriptionRecovery } from "./threadSubscriptionRecovery.ts";
import {
  formatHistoryError,
  matchesThreadSnapshot,
  type ThreadResumeCache,
  type ThreadResumeSnapshot,
} from "./threadResumeCache.ts";

const MAX_AUTO_LOAD_EARLIER_PAGES = 3;

/** The result of an explicit catch-up request (pull to refresh) on a mounted thread. */
export type ThreadCatchUpOutcome =
  /** A resubscribe attempt that started after the request applied its completion marker. */
  | "synchronized"
  /** That attempt's host has no completion marker: nothing proves the catch-up. Not success. */
  | "unconfirmed"
  /** The attempt's stream failed, the thread was deleted, or its state was disposed. */
  | "failed"
  /** No mounted thread state for this environment and thread. */
  | "unavailable"
  /** The budget ended (or the caller aborted) first. Not success. */
  | "timeout";

export const DEFAULT_THREAD_CATCH_UP_TIMEOUT_MS = 10_000;

interface ThreadCatchUpClaim {
  readonly outcome: Promise<ThreadCatchUpOutcome>;
  /** The caller gave up; the last one to give up drops the pending waiter. */
  readonly release: () => void;
}

interface MountedThreadCatchUp {
  readonly owner: object;
  readonly request: () => ThreadCatchUpClaim;
}

// Mounted thread states by environment and thread; the newest mount wins.
const mountedThreadCatchUps = new Map<string, MountedThreadCatchUp>();

/**
 * Resubscribes the mounted thread from its cursor and settles when an attempt that started
 * after this request confirms it caught up. Concurrent requests share one pending attempt.
 */
export function requestThreadCatchUp(
  environmentId: EnvironmentIdType,
  threadId: ThreadIdType,
  options: { readonly timeoutMs?: number; readonly signal?: AbortSignal } = {},
): Promise<ThreadCatchUpOutcome> {
  const mounted = mountedThreadCatchUps.get(threadKey({ environmentId, threadId }));
  if (mounted === undefined) return Promise.resolve("unavailable");
  const signal = options.signal;
  if (signal?.aborted === true) return Promise.resolve("timeout");
  const claim = mounted.request();
  return new Promise((resolve) => {
    let done = false;
    const finish = (outcome: ThreadCatchUpOutcome, gaveUp: boolean) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      signal?.removeEventListener("abort", onAbort);
      if (gaveUp) claim.release();
      resolve(outcome);
    };
    const onAbort = () => finish("timeout", true);
    const timer = setTimeout(
      () => finish("timeout", true),
      options.timeoutMs ?? DEFAULT_THREAD_CATCH_UP_TIMEOUT_MS,
    );
    signal?.addEventListener("abort", onAbort, { once: true });
    void claim.outcome.then((outcome) => finish(outcome, false));
  });
}

interface ThreadCatchUpWaiter {
  readonly requestedAfterAttempt: number;
  boundAttempt: number | null;
  claims: number;
  readonly outcome: Promise<ThreadCatchUpOutcome>;
  readonly resolve: (outcome: ThreadCatchUpOutcome) => void;
}

export const makeEnvironmentThreadState = Effect.fn("EnvironmentThreadState.make")(function* (
  threadId: ThreadIdType,
  resumeCache?: ThreadResumeCache,
  onThreadDeleted?: (environmentId: EnvironmentIdType, threadId: ThreadIdType) => void,
) {
  const supervisor = yield* EnvironmentSupervisor.EnvironmentSupervisor;
  const cache = yield* Persistence.EnvironmentCacheStore;
  const snapshotLoader = yield* ThreadSnapshotLoader.ThreadSnapshotLoader;
  const historyController = yield* Effect.serviceOption(
    ThreadHistoryController.ThreadHistoryController,
  );
  const httpClient = yield* Effect.serviceOption(HttpClient.HttpClient);
  const dpopSigner = yield* Effect.serviceOption(ManagedRelay.ManagedRelayDpopSigner);
  const remoteAuthorization = yield* Effect.serviceOption(
    RemoteEnvironmentAuthorization.RemoteEnvironmentAuthorization,
  );
  const wakeups = yield* Effect.serviceOption(ConnectionWakeups.ConnectionWakeups);
  const environmentId = supervisor.target.environmentId;
  StreamDiagnostics.noteThreadStreamOpened(environmentId, threadId);
  yield* Effect.addFinalizer(() =>
    Effect.sync(() => StreamDiagnostics.noteThreadStreamClosed(environmentId, threadId)),
  );
  const candidate = resumeCache?.snapshot;
  const retained =
    candidate &&
    Option.isSome(candidate.state.data) &&
    hasMissingPendingRequestCard(candidate.state.data.value)
      ? undefined
      : candidate;
  const owner = {};
  if (resumeCache) resumeCache.owner = owner;
  const loaded =
    retained === undefined
      ? yield* cache.loadThread(environmentId, threadId).pipe(
          Effect.catch((error) =>
            Effect.logWarning("Could not load cached thread.").pipe(
              Effect.annotateLogs({
                environmentId,
                threadId,
                error: error.message,
              }),
              Effect.as(Option.none<OrchestrationV2ThreadDetailSnapshot>()),
            ),
          ),
        )
      : Option.none<OrchestrationV2ThreadDetailSnapshot>();
  const cached = Option.filter(
    loaded,
    (snapshot) => !hasMissingPendingRequestCard(snapshot.projection),
  );
  const cachedThread = Option.map(cached, (snapshot) => snapshot.projection);
  // Seed the resume cursor from the cached snapshot so a warm cache can catch up
  // via `afterSequence` instead of re-downloading the full thread body.
  const initialSequence =
    retained?.sequence ??
    Option.match(cached, { onNone: () => 0, onSome: (snapshot) => snapshot.snapshotSequence });
  const initialState: EnvironmentThreadState = retained
    ? cachedThreadState(retained.state)
    : {
        data: cachedThread,
        status: statusWithoutLiveData(cachedThread),
        error: Option.none(),
        history: Option.match(cached, {
          onNone: () => EMPTY_THREAD_HISTORY_META,
          onSome: historyMetaFromCachedSnapshot,
        }),
        sequence: initialSequence,
      };
  const state = yield* SubscriptionRef.make(initialState);
  const canLoadHistory = Option.isSome(httpClient) && Option.isSome(historyController);
  const acceptsBoundedSocketSnapshots = yield* Ref.make(canLoadHistory);
  const lastSequence = yield* SubscriptionRef.make(initialSequence);
  let committed: ThreadResumeSnapshot = {
    state: initialState,
    sequence: initialSequence,
    persisted: retained?.persisted ?? Option.isSome(cached),
    acceptsBoundedSnapshots: canLoadHistory,
  };
  if (resumeCache?.owner === owner) resumeCache.snapshot = committed;
  const awaitingCompletion = yield* Ref.make(false);
  let activeAttempt = 0;
  let catchUpWaiter: ThreadCatchUpWaiter | null = null;
  const catchUpRequests = yield* Queue.unbounded<void>();
  // Settles the pending catch-up; with an attempt, only when the waiter is bound to it.
  const settleCatchUp = (outcome: ThreadCatchUpOutcome, attempt?: number) => {
    const waiter = catchUpWaiter;
    if (waiter === null || (attempt !== undefined && waiter.boundAttempt !== attempt)) return;
    catchUpWaiter = null;
    waiter.resolve(outcome);
  };
  let catchUp: OrchestrationV2ResolvedThreadStreamItem[] = [];
  const applyLock = yield* Semaphore.make(1);
  // Save only completed data/cursor updates. A canceled scope must not cache
  // a cursor whose event has not reached the data yet.
  const announceRequests = makeThreadRequestsResolvedAnnouncer(environmentId, threadId);
  const remember = Effect.gen(function* () {
    const current = yield* SubscriptionRef.get(state);
    const sequence = yield* SubscriptionRef.get(lastSequence);
    // Only a synchronized projection from the scope that owns the thread is
    // authoritative: a cached one can predate a request the user already has
    // drafts for, and a superseded scope can lag its successor.
    const owns = resumeCache === undefined || resumeCache.owner === owner;
    if (owns && current.status === "deleted") announceRequests([]);
    else if (owns && current.status === "live" && Option.isSome(current.data))
      announceRequests(current.data.value.runtimeRequests);
    committed = {
      state: current,
      sequence,
      acceptsBoundedSnapshots: yield* Ref.get(acceptsBoundedSocketSnapshots),
      persisted:
        committed.persisted &&
        matchesThreadSnapshot(committed, Option.getOrNull(current.data), sequence, current.history),
    };
    if (resumeCache?.owner === owner) resumeCache.snapshot = committed;
  });
  const persistence = yield* Queue.sliding<OrchestrationV2ThreadDetailSnapshot>(1);
  let queuedSnapshot = Option.getOrUndefined(cached);
  let savedSnapshot = queuedSnapshot;
  const queuePersist = (snapshot: OrchestrationV2ThreadDetailSnapshot) =>
    Effect.suspend(() => {
      queuedSnapshot = snapshot;
      return Queue.offer(persistence, snapshot);
    });

  const persist = Effect.fn("EnvironmentThreadState.persist")(function* (
    snapshot: OrchestrationV2ThreadDetailSnapshot,
  ) {
    if (resumeCache !== undefined && resumeCache.owner !== owner) return;
    if (committed.state.status === "deleted") return;
    if (
      committed.persisted &&
      matchesThreadSnapshot(
        committed,
        snapshot.projection,
        snapshot.snapshotSequence,
        historyMetaFromCachedSnapshot(snapshot),
      )
    )
      return;
    yield* cache.saveThread(environmentId, snapshot).pipe(
      Effect.tap(() =>
        Effect.sync(() => {
          savedSnapshot = snapshot;
          if (
            !matchesThreadSnapshot(
              committed,
              snapshot.projection,
              snapshot.snapshotSequence,
              historyMetaFromCachedSnapshot(snapshot),
            )
          )
            return;
          committed = { ...committed, persisted: true };
          if (resumeCache?.owner === owner) resumeCache.snapshot = committed;
        }),
      ),
      Effect.catch((error) =>
        Effect.logWarning("Could not persist the thread cache.").pipe(
          Effect.annotateLogs({
            environmentId,
            threadId,
            error: error.message,
          }),
        ),
      ),
    );
  });

  yield* Effect.addFinalizer(() =>
    Effect.suspend(() => {
      const { state: current, sequence: snapshotSequence } = committed;
      return Option.match(current.data, {
        onNone: () => Effect.void,
        onSome: (projection) =>
          !current.history.expanded
            ? persist(
                snapshotToPersist(
                  snapshotSequence,
                  projection,
                  current.history,
                  committed.acceptsBoundedSnapshots === true,
                ),
              )
            : // The consumer may still be waiting out its delay; an expanded thread queues
              // only cache repairs, which must survive leaving the thread.
              queuedSnapshot !== undefined && queuedSnapshot !== savedSnapshot
              ? persist(queuedSnapshot)
              : Effect.void,
      });
    }),
  );

  yield* runCachePersistence(persistence, persist).pipe(Effect.forkScoped);

  const noteStatus = SubscriptionRef.get(state).pipe(
    Effect.map((current) =>
      StreamDiagnostics.noteThreadStreamStatus(
        environmentId,
        threadId,
        current.status,
        Option.isSome(current.error),
      ),
    ),
  );
  const setConnecting = SubscriptionRef.update(state, (current) =>
    current.status === "deleted" || Option.isSome(current.error)
      ? current
      : {
          ...current,
          status: "synchronizing" as const,
          error: Option.none(),
        },
  );
  const setReady = SubscriptionRef.update(state, (current) =>
    current.status === "live" || current.status === "deleted" || Option.isSome(current.error)
      ? current
      : {
          ...current,
          status: "synchronizing" as const,
          error: Option.none(),
        },
  );
  const setDisconnected = Effect.gen(function* () {
    catchUp = [];
    yield* Ref.set(awaitingCompletion, false);
    yield* SubscriptionRef.update(state, (current) => ({
      ...current,
      status: current.status === "deleted" ? current.status : statusWithoutLiveData(current.data),
    }));
  });
  // Null is a text resync: it shows as synchronizing, never as an error.
  const setStreamError = (message: string | null, code?: string) =>
    Effect.sync(() => {
      catchUp = [];
    }).pipe(
      Effect.andThen(Ref.set(awaitingCompletion, false)),
      Effect.andThen(
        SubscriptionRef.update(state, (current) => ({
          ...current,
          status:
            current.status === "deleted"
              ? current.status
              : message === null
                ? "synchronizing"
                : statusWithoutLiveData(current.data),
          error: Option.fromNullishOr(message),
          errorCode: code,
        })),
      ),
      Effect.andThen(noteStatus),
    );

  const setThread = Effect.fn("EnvironmentThreadState.setThread")(function* (
    thread: OrchestrationV2ThreadProjection,
    options?: {
      readonly resetHistory?: boolean;
      readonly history?: ThreadHistoryMeta;
    },
  ) {
    const waiting = yield* Ref.get(awaitingCompletion);
    const sequence = yield* SubscriptionRef.get(lastSequence);
    // Atomic with concurrent history meta updates: never get-then-set the whole
    // state when only the projection changes. Bounded installs pass history so
    // projection + cursor persist together in one enqueue.
    const next = yield* SubscriptionRef.updateAndGet(state, (previous) => {
      const history =
        options?.history !== undefined
          ? options.history
          : options?.resetHistory === true
            ? EMPTY_THREAD_HISTORY_META
            : previous.history;
      return {
        ...previous,
        data: Option.some(thread),
        status: Option.isSome(previous.error)
          ? ("cached" as const)
          : waiting
            ? ("synchronizing" as const)
            : ("live" as const),
        error: previous.error,
        history,
        sequence,
      };
    });
    // Active projections can update many times per second and retain large tool
    // payloads. Persist once the run settles so cache encoding stays off the
    // streaming path. Progressive meta rides along when the window is incomplete.
    if (shouldPersistThread(thread, next.history)) {
      const snapshotSequence = yield* SubscriptionRef.get(lastSequence);
      yield* queuePersist(
        snapshotToPersist(
          snapshotSequence,
          thread,
          next.history,
          yield* Ref.get(acceptsBoundedSocketSnapshots),
        ),
      );
    }
  });

  const patchHistoryMeta = (patch: (history: ThreadHistoryMeta) => ThreadHistoryMeta) =>
    SubscriptionRef.update(state, (current) => ({
      ...current,
      history: patch(current.history),
    }));

  const setDeleted = Effect.fn("EnvironmentThreadState.setDeleted")(function* () {
    catchUp = [];
    settleCatchUp("failed");
    yield* Ref.set(awaitingCompletion, false);
    yield* SubscriptionRef.set(state, {
      data: Option.none(),
      status: "deleted",
      error: Option.none(),
      history: EMPTY_THREAD_HISTORY_META,
      sequence: yield* SubscriptionRef.get(lastSequence),
    });
    yield* noteStatus;
    yield* remember;
    if (resumeCache !== undefined && resumeCache.owner !== owner) return;
    yield* cache.removeThread(environmentId, threadId).pipe(
      Effect.catch((error) =>
        Effect.logWarning("Could not remove the cached thread.").pipe(
          Effect.annotateLogs({
            environmentId,
            threadId,
            error: error.message,
          }),
        ),
      ),
    );
  });

  const noteEvents = (
    fresh: ReadonlyArray<ThreadStreamEventItem>,
    unknown: number,
    sequence: number,
  ) =>
    SubscriptionRef.get(state).pipe(
      Effect.map((latest) =>
        StreamDiagnostics.noteThreadStreamEvents(environmentId, threadId, {
          known: fresh.length,
          unknown,
          sequence,
          eventType: fresh.at(-1)?.event.type ?? null,
          reply: StreamDiagnostics.replyProgress(fresh, Option.getOrNull(latest.data)),
          status: latest.status,
          hasError: Option.isSome(latest.error),
        }),
      ),
    );

  // A subagent can settle on the server without an event a replay would carry, so a cached
  // live subagent opens with a snapshot rather than resuming from the saved cursor.
  const recovery = yield* makeThreadSubscriptionRecovery({
    isCold: () => Option.isNone(SubscriptionRef.getUnsafe(state).data),
    initialNeedsFreshSnapshot: Option.exists(cachedThread, (thread) =>
      thread.subagents.some((subagent) => isOrchestrationV2WorkActive(subagent.status)),
    ),
    setStreamError,
    logAttributes: { environmentId, threadId },
  });

  // Folds an entire batch (including coalesced catch-up + synchronized) in one SubscriptionRef update.
  const applyBatchLocked = Effect.fnUntraced(function* (
    items: ReadonlyArray<OrchestrationV2ResolvedThreadStreamItem>,
  ) {
    if (items.length === 0) return;
    const appliedSequence = yield* SubscriptionRef.get(lastSequence);
    const prepared = prepareThreadStreamBatch(items, appliedSequence);
    if (prepared.items.length === 0) return;

    for (const entry of prepared.items) {
      if (entry.kind === "unknown-event") {
        yield* Effect.logDebug("Skipped a thread event type this client does not know.").pipe(
          Effect.annotateLogs({
            environmentId,
            threadId,
            eventType: entry.eventType.slice(0, 64),
            sequence: entry.sequence,
          }),
        );
      }
    }
    if (prepared.sequenceChanged) {
      yield* SubscriptionRef.set(lastSequence, prepared.sequence);
    }

    const initialWaiting = yield* Ref.get(awaitingCompletion);
    if (prepared.sawSynchronized) {
      yield* Ref.set(awaitingCompletion, false);
    }

    const result = yield* SubscriptionRef.modifySome(state, (initial) =>
      foldThreadStreamBatch(initial, prepared, initialWaiting),
    );

    let freshEvents: ThreadStreamEventItem[] = [];
    let unknownCount = 0;
    let segmentSequence = appliedSequence;
    const flushEventDiagnostics = Effect.suspend(() => {
      if (freshEvents.length === 0 && unknownCount === 0) return Effect.void;
      const batch = freshEvents;
      const unknown = unknownCount;
      const seq = segmentSequence;
      freshEvents = [];
      unknownCount = 0;
      return noteEvents(batch, unknown, seq);
    });
    for (const entry of prepared.items) {
      if (entry.kind === "event") {
        freshEvents.push(entry.item);
        segmentSequence = entry.sequence;
        if (entry.item.event.type === "thread.deleted") break;
        continue;
      }
      if (entry.kind === "unknown-event") {
        unknownCount += 1;
        segmentSequence = entry.sequence;
        continue;
      }
      yield* flushEventDiagnostics;
      if (entry.kind === "snapshot") {
        StreamDiagnostics.noteThreadStreamSnapshot(environmentId, threadId, {
          sequence: entry.item.snapshotSequence,
          source: "socket",
          reply: StreamDiagnostics.snapshotReply(entry.projection),
        });
        yield* noteStatus;
      } else if (entry.kind === "synchronized") {
        StreamDiagnostics.noteThreadStreamSynchronized(environmentId, threadId);
        yield* noteStatus;
      }
    }
    yield* flushEventDiagnostics;

    if (prepared.sawSnapshot) {
      yield* recovery.snapshotApplied;
    }
    if (result._tag === "delete") {
      yield* notifyThreadDeleted(onThreadDeleted, environmentId, threadId);
      yield* setDeleted();
      return;
    }
    // Only the attempt this batch belongs to (the active one) can confirm a catch-up.
    if (prepared.sawSynchronized) settleCatchUp("synchronized", activeAttempt);
    if (
      result._tag === "applied" &&
      result.dataChanged &&
      result.projection !== null &&
      shouldPersistThread(result.projection, result.history)
    ) {
      const snapshotSequence = yield* SubscriptionRef.get(lastSequence);
      yield* queuePersist(
        snapshotToPersist(
          snapshotSequence,
          result.projection,
          result.history,
          yield* Ref.get(acceptsBoundedSocketSnapshots),
        ),
      );
    }
  });

  // Per-batch streaming does not need its own trace span.
  const applyTaggedItems = Effect.fnUntraced(function* (
    tagged: ReadonlyArray<
      readonly [attempt: number, item: OrchestrationV2ResolvedThreadStreamItem]
    >,
  ) {
    yield* applyLock.withPermits(1)(
      Effect.gen(function* () {
        const items: OrchestrationV2ResolvedThreadStreamItem[] = [];
        let matchedAttempt = false;
        for (const [attempt, item] of tagged) {
          if (attempt !== activeAttempt) continue;
          matchedAttempt = true;
          if (isDurableThreadStreamItem(item)) items.push(item);
        }
        if (!matchedAttempt) return;
        if (items.length === 0) {
          yield* recovery.applied;
          return;
        }

        if (!(yield* Ref.get(awaitingCompletion))) {
          yield* applyBatchLocked(items);
          yield* remember;
          yield* recovery.applied;
          return;
        }

        if (completesThreadCatchUp(items)) {
          const batch = catchUp.length > 0 ? [...catchUp, ...items] : items;
          catchUp = [];
          yield* applyBatchLocked(batch);
          yield* remember;
          yield* recovery.applied;
          return;
        }

        const current = yield* SubscriptionRef.get(state);
        const coldSplit = Option.isNone(current.data)
          ? splitColdSnapshotCatchUp(catchUp, items)
          : undefined;
        if (coldSplit !== undefined) {
          catchUp = coldSplit.remaining;
          yield* applyBatchLocked(coldSplit.immediate);
          yield* remember;
          yield* recovery.applied;
          return;
        }

        catchUp.push(...items);
        // On a silent warm resume, only flip to synchronizing once replay items arrive
        // without the completion marker yet.
        yield* SubscriptionRef.updateSome(state, (previous) =>
          previous.status === "deleted" ||
          previous.status === "synchronizing" ||
          Option.isSome(previous.error)
            ? Option.none()
            : Option.some({ ...previous, status: "synchronizing" as const, error: Option.none() }),
        );
        yield* noteStatus;
        yield* recovery.applied;
      }),
    );
  });

  const loadEarlier = Effect.fn("EnvironmentThreadState.loadEarlier")(function* (
    throughEntryId?: string,
    workAnchorId?: string,
  ): Effect.fn.Return<ThreadHistoryController.ThreadHistoryLoadEarlierResult> {
    const workCursor = (latest: EnvironmentThreadState) =>
      Option.getOrNull(latest.data)?.visibleTurnItems.find(
        (row) => row.sourceItemId === workAnchorId,
      )?.item.deferredWork?.cursor ?? null;
    const current = yield* SubscriptionRef.get(state);
    const initialCursor =
      workAnchorId === undefined ? current.history.historyCursor : workCursor(current);
    if (
      current.status === "deleted" ||
      Option.isNone(current.data) ||
      initialCursor === null ||
      (workAnchorId === undefined && !current.history.hasMoreHistory)
    )
      return { _tag: "noop" };
    if (workAnchorId === undefined && current.history.loading) return { _tag: "busy" };
    let requestCursor = initialCursor;
    const isCurrent = (latest: EnvironmentThreadState) =>
      workAnchorId === undefined
        ? isActiveHistoryRequestCursor(requestCursor, latest.history)
        : workCursor(latest) === requestCursor;
    const staleResult = (
      latest: EnvironmentThreadState,
    ): ThreadHistoryController.ThreadHistoryLoadEarlierResult =>
      workAnchorId !== undefined && workCursor(latest) !== null
        ? { _tag: "error", message: "Work history changed. Retry loading it." }
        : { _tag: "noop" };
    if (workAnchorId === undefined)
      yield* patchHistoryMeta((history) =>
        isActiveHistoryRequestCursor(requestCursor, history)
          ? { ...history, loading: true, error: null }
          : history,
      );
    const failLoad = (message: string) =>
      SubscriptionRef.modify(
        state,
        (
          latest,
        ): readonly [
          ThreadHistoryController.ThreadHistoryLoadEarlierResult,
          EnvironmentThreadState,
        ] =>
          isCurrent(latest)
            ? [
                { _tag: "error", message },
                {
                  ...latest,
                  history:
                    workAnchorId === undefined
                      ? { ...latest.history, loading: false, error: message }
                      : latest.history,
                },
              ]
            : [staleResult(latest), latest],
      );

    const runLoad = Effect.gen(function* () {
      let autoPages = 0;
      while (true) {
        const preparedOption = yield* SubscriptionRef.get(supervisor.prepared);
        if (Option.isNone(preparedOption) || Option.isNone(httpClient))
          return yield* failLoad("Environment is not connected.");
        const views =
          workAnchorId !== undefined
            ? ["work" as const]
            : throughEntryId === undefined
              ? [undefined]
              : ["conversation" as const, undefined];
        let nextCursor: string | null = null;
        for (const view of views) {
          const pageResult = yield* fetchEnvironmentThreadHistoryPage({
            prepared: preparedOption.value,
            threadId,
            cursor: requestCursor,
            throughEntryId: workAnchorId ?? throughEntryId,
            view,
            signer: dpopSigner,
            remoteAuthorization,
          }).pipe(Effect.provideService(HttpClient.HttpClient, httpClient.value), Effect.result);
          if (Result.isFailure(pageResult))
            return yield* failLoad(formatHistoryError(pageResult.failure));
          const page = pageResult.success;
          const complete = view !== "conversation";
          if (complete && workAnchorId === undefined && throughEntryId === undefined) {
            autoPages += 1;
          }
          const keepPaging =
            complete &&
            (workAnchorId !== undefined
              ? page.nextCursor !== null
              : throughEntryId === undefined &&
                page.hasMoreHistory &&
                !page.items.some(({ item }) => startsTurn(item)) &&
                autoPages < MAX_AUTO_LOAD_EARLIER_PAGES);
          if (keepPaging && (page.nextCursor === null || page.nextCursor === requestCursor))
            return yield* failLoad(
              workAnchorId === undefined
                ? "History did not advance."
                : "Work history did not advance.",
            );
          const waiting = yield* Ref.get(awaitingCompletion);
          const result = yield* applyLock.withPermits(1)(
            SubscriptionRef.modify(
              state,
              (
                latest,
              ): readonly [
                ThreadHistoryController.ThreadHistoryLoadEarlierResult,
                EnvironmentThreadState,
              ] => {
                if (!isCurrent(latest)) return [staleResult(latest), latest];
                if (Option.isNone(latest.data) || latest.status === "deleted")
                  return [{ _tag: "noop" }, { ...latest, history: EMPTY_THREAD_HISTORY_META }];
                return [
                  { _tag: "loaded" },
                  {
                    ...latest,
                    data: Option.some(
                      mergeOlderSubagentsIntoProjection(
                        mergeOlderHistoryIntoProjection(
                          latest.data.value,
                          page.items,
                          workAnchorId === undefined
                            ? undefined
                            : { anchorId: workAnchorId, nextCursor: page.nextCursor },
                        ),
                        page.subagents,
                      ),
                    ),
                    status:
                      workAnchorId === undefined && complete && waiting
                        ? "synchronizing"
                        : latest.status,
                    history:
                      workAnchorId === undefined && complete
                        ? { ...applyHistoryPageMeta(latest.history, page), loading: keepPaging }
                        : { ...latest.history, expanded: true },
                  },
                ];
              },
            ),
          );
          if (result._tag !== "loaded") return result;
          if (complete) yield* applyLock.withPermits(1)(remember);
          nextCursor = keepPaging ? page.nextCursor : null;
        }
        if (nextCursor === null) return { _tag: "loaded" } as const;
        requestCursor = nextCursor;
      }
    });
    return yield* runLoad.pipe(
      Effect.onInterrupt(() =>
        SubscriptionRef.update(state, (latest) => ({
          ...latest,
          history: clearActiveHistoryLoading(requestCursor, latest.history),
        })),
      ),
    );
  });

  // A cached item can stay running after the server finished it, and no event will ever
  // name it again: it can sit outside every bounded window, and a repeated Stop records
  // nothing new. Stop asks the server about each pending item instead of
  // inferring status from what a snapshot omits, and settles only those items.
  const reconcilePendingWork = Effect.fn("EnvironmentThreadState.reconcilePendingWork")(
    function* () {
      const current = yield* SubscriptionRef.get(state);
      if (current.status === "deleted" || Option.isNone(current.data)) return;
      const pending = pendingBackgroundTurnItems(current.data.value);
      if (pending.length === 0) return;
      const queried = new Set<string>(pending.map((item) => item.id));
      const fetched = yield* Effect.forEach(
        pending,
        (item) =>
          request(ORCHESTRATION_V2_WS_METHODS.getTurnItem, { threadId, itemId: item.id }).pipe(
            Effect.timeout("10 seconds"),
            Effect.map((result) => result.item),
            Effect.orElseSucceed(() => null),
          ),
        { concurrency: 4 },
      );
      const settled = new Map(
        fetched.flatMap((item) =>
          item === null || isOrchestrationV2WorkActive(item.status) ? [] : [[item.id, item]],
        ),
      );
      yield* applyLock.withPermits(1)(
        Effect.gen(function* () {
          const latest = yield* SubscriptionRef.get(state);
          if (latest.status === "deleted" || Option.isNone(latest.data)) return;
          const thread = settleTurnItems(threadId, latest.data.value, settled);
          if (thread !== latest.data.value) {
            yield* setThread(thread);
            yield* remember;
          }
          // An expanded timeline is never saved, so reload would bring the stale row back.
          // Repair the snapshot last handed to the cache instead, keeping its window and cursor.
          // A resumed state skipped the cache load, so read the saved snapshot then.
          if (shouldPersistThread(thread, latest.history)) return;
          // A terminal event that landed during the lookup is newer than any reply, and the
          // expanded live state never saves it, whatever the lookup returned.
          const latestItems = new Map(settled);
          for (const item of thread.turnItems) {
            if (queried.has(item.id) && !isOrchestrationV2WorkActive(item.status)) {
              latestItems.set(item.id, item);
            }
          }
          if (latestItems.size === 0) return;
          const saved =
            queuedSnapshot ??
            Option.getOrUndefined(
              yield* cache
                .loadThread(environmentId, threadId)
                .pipe(Effect.orElseSucceed(() => Option.none())),
            );
          if (saved === undefined) return;
          const projection = settleTurnItems(threadId, saved.projection, latestItems);
          if (projection !== saved.projection) yield* queuePersist({ ...saved, projection });
        }),
      );
    },
  );

  if (Option.isSome(historyController)) {
    const scope = yield* Scope.Scope;
    const registration = yield* historyController.value.register(environmentId, threadId, {
      loadEarlier: (throughEntryId, workAnchorId) =>
        loadEarlier(throughEntryId, workAnchorId).pipe(
          Effect.forkIn(scope),
          Effect.flatMap(Fiber.join),
        ),
      reconcilePendingWork: () =>
        reconcilePendingWork().pipe(
          Effect.provideService(EnvironmentSupervisor.EnvironmentSupervisor, supervisor),
          Effect.forkIn(scope),
          Effect.flatMap(Fiber.join),
        ),
    });
    yield* Effect.addFinalizer(() => historyController.value.unregister(registration));
  }

  yield* SubscriptionRef.changes(supervisor.state).pipe(
    Stream.runForEach((connectionState) => {
      const phase = connectionProjectionPhase(connectionState);
      const update =
        phase === "synchronizing"
          ? setConnecting
          : phase === "disconnected"
            ? setDisconnected
            : setReady;
      return Effect.andThen(update, noteStatus);
    }),
    Effect.forkScoped,
  );

  const foregroundResubscriptions =
    Option.getOrUndefined(wakeups)?.changes.pipe(
      Stream.filter(ConnectionWakeups.shouldResubscribeAfterWakeup),
    ) ?? Stream.never;

  const requestCatchUp = (): ThreadCatchUpClaim => {
    if (SubscriptionRef.getUnsafe(state).status === "deleted") {
      return { outcome: Promise.resolve("failed"), release: () => {} };
    }
    let waiter = catchUpWaiter;
    if (waiter === null) {
      let resolve!: (outcome: ThreadCatchUpOutcome) => void;
      const outcome = new Promise<ThreadCatchUpOutcome>((settle) => {
        resolve = settle;
      });
      waiter = { requestedAfterAttempt: activeAttempt, boundAttempt: null, claims: 0, outcome, resolve };
      catchUpWaiter = waiter;
      // The same resubscribe path a long-background wakeup takes; the cursor resume is unchanged.
      Queue.offerUnsafe(catchUpRequests, undefined);
    }
    waiter.claims += 1;
    const claimed = waiter;
    let released = false;
    return {
      outcome: claimed.outcome,
      release: () => {
        if (released) return;
        released = true;
        claimed.claims -= 1;
        if (claimed.claims === 0 && catchUpWaiter === claimed) catchUpWaiter = null;
      },
    };
  };
  const catchUpKey = threadKey({ environmentId, threadId });
  yield* Effect.acquireRelease(
    Effect.sync(() => {
      const mounted: MountedThreadCatchUp = { owner: {}, request: requestCatchUp };
      mountedThreadCatchUps.set(catchUpKey, mounted);
      return mounted;
    }),
    (mounted) =>
      Effect.sync(() => {
        if (mountedThreadCatchUps.get(catchUpKey) === mounted) mountedThreadCatchUps.delete(catchUpKey);
        settleCatchUp("failed");
      }),
  );
  const failCatchUpAttempt = Effect.sync(() => settleCatchUp("failed", activeAttempt));

  // Only the first subscription after a warm live resume keeps the retained
  // status. A replacement session or foreground resubscribe on the same scope
  // may have missed events, so those show sync progress until confirmed.
  const resumingLive = yield* Ref.make(initialState.status === "live");
  const markSynchronizing = Effect.gen(function* () {
    if (yield* Ref.get(resumingLive)) return;
    yield* SubscriptionRef.update(state, (current) =>
      current.status === "deleted" || (current.errorCode === "remote_outdated" && Option.isSome(current.error))
        ? current
        : { ...current, status: "synchronizing" as const, error: Option.none() },
    );
    yield* noteStatus;
  });

  yield* markSynchronizing;
  yield* Effect.forkScoped(
    subscribeThreadItems(
      threadId,
      Effect.fn("EnvironmentThreadState.makeSubscribeInput")(function* (session, attempt) {
        yield* applyLock.withPermits(1)(
          Effect.sync(() => {
            activeAttempt = attempt;
            catchUp = [];
            // Bind the pending catch-up to the newest attempt started after the request.
            if (catchUpWaiter !== null && attempt > catchUpWaiter.requestedAfterAttempt) {
              catchUpWaiter.boundAttempt = attempt;
            }
          }),
        );
        let current = yield* SubscriptionRef.get(state);
        // A delete event already cleared this thread. Park without opening the socket.
        if (current.status === "deleted" && recovery.parksDeleted()) {
          return yield* Effect.never;
        }

        const config = Option.getOrUndefined(yield* Effect.option(session.initialConfig));
        const supportsCompletionMarker = config?.threadResumeCompletionMarker === true;
        yield* applyLock.withPermits(1)(
          Effect.gen(function* () {
            if (activeAttempt !== attempt) return;
            catchUp = [];
            yield* Ref.set(awaitingCompletion, supportsCompletionMarker);
            if (!supportsCompletionMarker) settleCatchUp("unconfirmed", attempt);
          }),
        );
        yield* markSynchronizing;
        yield* Ref.set(resumingLive, false);

        if (
          Option.isNone(current.data) &&
          !recovery.openColdOverSocket(canLoadHistory && config?.threadSnapshotPagination === true)
        ) {
          const prepared = yield* SubscriptionRef.get(supervisor.prepared).pipe(
            Effect.flatMap(
              Option.match({
                onSome: Effect.succeed,
                onNone: () =>
                  SubscriptionRef.changes(supervisor.prepared).pipe(
                    Stream.filter(Option.isSome),
                    Stream.map((value) => value.value),
                    Stream.runHead,
                    Effect.map(Option.getOrThrow),
                  ),
              }),
            ),
          );
          const httpResult: ThreadSnapshotLoader.ThreadSnapshotLoadResult =
            yield* snapshotLoader.load(prepared, threadId);
          switch (httpResult._tag) {
            case "present": {
              yield* recovery.found;
              if (canLoadHistory && httpResult.history !== undefined) {
                yield* Ref.set(acceptsBoundedSocketSnapshots, true);
              }
              // Atomic projection + progressive meta so a settled bounded window
              // never persists as a complete full-timeline cache entry. Socket
              // snapshots still go through applyItem (resetHistory).
              yield* applyLock.withPermits(1)(
                Effect.gen(function* () {
                  yield* SubscriptionRef.set(lastSequence, httpResult.snapshot.snapshotSequence);
                  const history: ThreadHistoryMeta =
                    httpResult.history !== undefined
                      ? {
                          historyCursor: httpResult.history.historyCursor,
                          hasMoreHistory: httpResult.history.hasMoreHistory,
                          loading: false,
                          error: null,
                          expanded: false,
                          latestLocalTurnOrdinal: httpResult.history.latestLocalTurnOrdinal ?? null,
                        }
                      : EMPTY_THREAD_HISTORY_META;
                  yield* setThread(httpResult.snapshot.projection, { history });
                  StreamDiagnostics.noteThreadStreamSnapshot(environmentId, threadId, {
                    sequence: httpResult.snapshot.snapshotSequence,
                    source: "http",
                    reply: StreamDiagnostics.snapshotReply(httpResult.snapshot.projection),
                  });
                  yield* Effect.andThen(remember, recovery.snapshotApplied);
                }),
              );
              current = yield* SubscriptionRef.get(state);
              break;
            }
            case "missing": {
              if (current.status !== "deleted") yield* setDeleted();
              // A 404 also means "not created yet". Only a delete event may outlive this mount.
              if (resumeCache?.owner === owner) resumeCache.snapshot = undefined;
              yield* recovery.missed;
              return yield* Effect.never;
            }
            case "unavailable": {
              break;
            }
          }
        }

        const sequence = yield* SubscriptionRef.get(lastSequence);
        const canResume = Option.isSome(current.data) && !(yield* recovery.needsFreshSnapshot);
        const acceptBoundedSnapshot = yield* Ref.get(acceptsBoundedSocketSnapshots);
        StreamDiagnostics.noteThreadStreamSubscribed(environmentId, threadId, {
          afterSequence: canResume ? sequence : null,
          completionMarker: supportsCompletionMarker,
        });
        if (!supportsCompletionMarker && canResume) {
          yield* SubscriptionRef.updateSome(state, (value) =>
            value.status === "deleted" || (value.status === "live" && Option.isNone(value.error))
              ? Option.none()
              : Option.some({ ...value, status: "live" as const, error: Option.none() }),
          );
        }

        return {
          threadId,
          ...(canResume ? { afterSequence: sequence } : {}),
          ...(supportsCompletionMarker ? { requestCompletionMarker: true as const } : {}),
          ...(acceptBoundedSnapshot
            ? {
                acceptBoundedSnapshot: true as const,
                acceptDeferredWork: true as const,
                acceptCompactTurnItems: true as const,
                acceptCompactIds: true as const,
              }
            : {}),
          acceptCompactVisits: true as const,
          acceptDedupedBodies: true as const,
        };
      }),
      {
        onDefect: (cause) => Effect.andThen(failCatchUpAttempt, recovery.onDefect(cause)),
        onExpectedFailure: (cause) =>
          Effect.andThen(failCatchUpAttempt, recovery.onExpectedFailure(cause)),
        retryExpectedFailureAfter: recovery.retryExpectedFailureAfter,
        resubscribe: Stream.merge(
          Stream.merge(foregroundResubscriptions, recovery.resubscriptions),
          Stream.fromQueue(catchUpRequests),
        ),
      },
    ).pipe(Stream.runForEachArray(applyTaggedItems), recovery.restartAfterDefect),
  );

  return state;
});

export function createEnvironmentThreadStateAtoms<R, E>(
  runtime: Atom.AtomRuntime<
    | EnvironmentRegistry.EnvironmentRegistry
    | Persistence.EnvironmentCacheStore
    | ThreadSnapshotLoader.ThreadSnapshotLoader
    | R,
    E
  >,
  onThreadDeleted?: (environmentId: EnvironmentIdType, threadId: ThreadIdType) => void,
) {
  // Cache definitions must outlive collectible live-atom definitions. The
  // registry retains these nodes without retaining environment or RPC scopes.
  const retention = createThreadResumeRetention();
  const family = Atom.family((key: string) => {
    const { environmentId, threadId } = parseThreadKey(key);
    const resumeAtom = retention.family(key);
    return runtime
      .atom(
        (get) => {
          get.mount(resumeAtom);
          const resume = get.once(resumeAtom);
          get.addFinalizer(retention.activate(get.registry, resume));
          const live = threadStateChanges(
            makeEnvironmentThreadState,
            environmentId,
            threadId,
            resume,
            onThreadDeleted,
          );
          return resume.snapshot === undefined
            ? live
            : Stream.concat(Stream.succeed(cachedThreadState(resume.snapshot.state)), live);
        },
        {
          initialValue: EMPTY_ENVIRONMENT_THREAD_STATE,
        },
      )
      .pipe(Atom.setIdleTTL(0), Atom.withLabel(`environment-thread-state:${key}`));
  });

  return {
    stateAtom: (environmentId: EnvironmentIdType, threadId: ThreadIdType) =>
      family(threadKey({ environmentId, threadId })),
  };
}

export * from "./archivedThreads.ts";
export * from "./checkpointDiff.ts";
export * as BoundedThreadSnapshotLoader from "./boundedThreadSnapshotHttp.ts";
export * as ThreadHistoryController from "./threadHistoryController.ts";
export type { ThreadHistoryLoadEarlierResult } from "./threadHistoryController.ts";
export * from "./threadHistoryMerge.ts";
export * from "./threadSnapshotHttp.ts";
export * from "./composerPathSearch.ts";
export * from "./threadCommands.ts";
export * from "./threadFeedback.ts";
export * from "./threadDetail.ts";
export * from "./threadFamilies.ts";
export * from "./olderSettledThreads.ts";
export * from "./threadShell.ts";
export * from "./threadState.ts";
