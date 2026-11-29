import { OrchestrationV2GetThreadProjectionError, ThreadId } from "@goat/contracts";
import { dedupeSnapshotBodies } from "@goat/shared/orchestrationV2DedupedBodies";
import * as Effect from "effect/Effect";
import * as Deferred from "effect/Deferred";
import * as Stream from "effect/Stream";
import { bufferLiveStreamScoped } from "./orchestration-v2/LiveStreamBudget.ts";
import { shouldUseBoundedThreadSnapshot } from "./orchestration-v2/boundedThreadSnapshot.ts";
import {
  coalesceLiveUpdatedEvents,
  coalesceThreadLiveStream,
} from "./orchestration-v2/ThreadLiveEventCoalescer.ts";
import * as ThreadManagementService from "./orchestration-v2/ThreadManagementService.ts";
import * as ThreadCommandExecutor from "./orchestration-v2/ThreadCommandExecutor.ts";
import * as ThreadHistoryArchive from "./orchestration-v2/ThreadHistoryArchive.ts";
import {
  buildBoundedThreadStreamSnapshot,
  decideThreadResume,
  isThreadReplayRawPayloadSafe,
  THREAD_RESUME_MAX_REPLAY_EVENTS,
  threadReplayEncodedBytes,
} from "./orchestration-v2/ThreadStream.ts";
import { withLegacyThreadVisits } from "./orchestration-v2/ThreadVisitWire.ts";
import { withLiveWireTransforms } from "./orchestration-v2/ThreadLiveTextAppend.ts";
import {
  projectDomainEventForWire,
  projectThreadProjectionForWire,
  threadStreamEventItem,
} from "./orchestration-v2/WireProjection.ts";
import {
  THREAD_HISTORY_PAGE_POLICY,
  THREAD_HISTORY_SNAPSHOT_ROW_LIMIT,
} from "./orchestration-v2/threadHistoryPaging.ts";
import * as OrchestrationEventStore from "./persistence/OrchestrationEventStore.ts";
import { rpcInitialItems } from "./rpcInitialItems.ts";

export const subscribeOrchestrationV2Thread = Effect.fn("ws.orchestrationV2.subscribeThread")(
  function* (input: {
    readonly threadId: ThreadId;
    readonly afterSequence?: number;
    readonly requestCompletionMarker?: boolean;
    readonly acceptBoundedSnapshot?: boolean;
    readonly acceptDeferredWork?: boolean;
    readonly acceptCompactTurnItems?: boolean;
    readonly acceptDedupedBodies?: boolean;
    readonly acceptCompactIds?: boolean;
    readonly acceptTextAppends?: boolean;
    readonly acceptCompactVisits?: boolean;
  }) {
    const threadManagement = yield* ThreadManagementService.ThreadManagementService;
    const dedupeBodies = input.acceptDedupedBodies === true;
    const withLiveDedupe = withLiveWireTransforms(input);
    const applicationEvents = yield* OrchestrationEventStore.OrchestrationEventStore;
    const archive = yield* ThreadHistoryArchive.ThreadHistoryArchive;
    const threadCommands = yield* ThreadCommandExecutor.ThreadCommandExecutor;
    yield* Effect.annotateCurrentSpan({
      "orchestration_v2.thread_id": input.threadId,
    });
    yield* threadManagement.ensureLegacyTranscript(input.threadId).pipe(
      Effect.mapError(
        (cause) =>
          new OrchestrationV2GetThreadProjectionError({
            threadId: input.threadId,
            message: `Failed to hydrate migrated thread ${input.threadId}`,
            cause,
          }),
      ),
    );
    return Stream.unwrap(
      Effect.gen(function* () {
        const ready = yield* Deferred.make<void>();
        const buffered = yield* bufferLiveStreamScoped(
          threadManagement.streamStoredEventsFrom({
            threadId: input.threadId,
            liveOnly: true,
            onReady: Deferred.succeed(ready, undefined).pipe(Effect.asVoid),
          }),
        );
        yield* Deferred.await(ready).pipe(Effect.raceFirst(buffered.failed));
        return yield* threadCommands
          .withLock(
            input.threadId,
            Effect.gen(function* () {
              const loadReplayThrough = (afterSequence: number, throughSequence: number) =>
                applicationEvents
                  .readAgentEvents({
                    threadId: input.threadId,
                    afterSequence,
                    throughSequence,
                    limit: THREAD_RESUME_MAX_REPLAY_EVENTS + 1,
                    // Downgrades can leave unknown rows; skip them and resume live from highWater so later events survive.
                    skipUnknownEventTypes: true,
                  })
                  .pipe(
                    Stream.map((stored) => ({
                      kind: "event" as const,
                      sequence: stored.sequence,
                      event: projectDomainEventForWire(stored.event),
                    })),
                    Stream.runCollect,
                    Effect.map((items) => Array.from(items)),
                    Effect.mapError(
                      (cause) =>
                        new OrchestrationV2GetThreadProjectionError({
                          threadId: input.threadId,
                          message: `Failed while replaying orchestration V2 thread ${input.threadId}`,
                          cause,
                        }),
                    ),
                  );

              const completionMarker =
                input.requestCompletionMarker === true
                  ? Stream.make({ kind: "synchronized" as const })
                  : Stream.empty;

              const loadSnapshot = Effect.fn("ws.orchestrationV2.loadThreadSnapshot")(function* () {
                return yield* threadCommands.withLockIfHeld(
                  input.threadId,
                  Effect.gen(function* () {
                    yield* archive.restore(input.threadId).pipe(
                      Effect.tapError((cause) =>
                        Effect.logWarning("Failed to restore archived thread history", {
                          threadId: input.threadId,
                          cause,
                        }),
                      ),
                      Effect.mapError(
                        (cause) =>
                          new OrchestrationV2GetThreadProjectionError({
                            threadId: input.threadId,
                            message: `Failed to restore archived thread ${input.threadId}`,
                            cause,
                          }),
                      ),
                    );
                    const useBoundedSnapshot = shouldUseBoundedThreadSnapshot(input);
                    const snapshot = yield* (
                      useBoundedSnapshot
                        ? threadManagement.getThreadSnapshotWindow(input.threadId, {
                            rowLimit: THREAD_HISTORY_SNAPSHOT_ROW_LIMIT,
                            deferWork: input.acceptDeferredWork === true,
                            userTurnLimit: THREAD_HISTORY_PAGE_POLICY.maxUserTurns,
                          })
                        : threadManagement.getThreadSnapshot(input.threadId)
                    ).pipe(
                      Effect.mapError(
                        (cause) =>
                          new OrchestrationV2GetThreadProjectionError({
                            threadId: input.threadId,
                            message: `Failed to load orchestration V2 thread ${input.threadId}`,
                            cause,
                          }),
                      ),
                    );
                    const { snapshotSequence } = snapshot;
                    return useBoundedSnapshot
                      ? buildBoundedThreadStreamSnapshot({
                          ...snapshot,
                          compactTurnItems: input.acceptCompactTurnItems === true,
                          dedupeBodies,
                          compactIds: input.acceptCompactIds === true,
                        })
                      : (() => {
                          const projection = projectThreadProjectionForWire(snapshot.projection);
                          return {
                            kind: "snapshot" as const,
                            snapshotSequence,
                            projection: dedupeBodies
                              ? dedupeSnapshotBodies(projection)
                              : projection,
                          };
                        })();
                  }),
                );
              });

              const eventStreamFrom = (afterSequence: number) =>
                buffered.stream.pipe(
                  Stream.filter((stored) => stored.sequence > afterSequence),
                  Stream.map(threadStreamEventItem),
                  coalesceThreadLiveStream,
                  Stream.mapError(
                    (cause) =>
                      new OrchestrationV2GetThreadProjectionError({
                        threadId: input.threadId,
                        message: `Failed while streaming orchestration V2 thread ${input.threadId}`,
                        cause,
                      }),
                  ),
                  withLegacyThreadVisits(input, loadSnapshot),
                );
              const snapshotThenLive = Effect.fn("ws.orchestrationV2.threadSnapshotThenLive")(
                function* () {
                  const snapshotItem = yield* loadSnapshot();
                  return withLiveDedupe(
                    Stream.concat(
                      Stream.concat(rpcInitialItems([snapshotItem]), completionMarker),
                      eventStreamFrom(snapshotItem.snapshotSequence),
                    ),
                  );
                },
              );

              if (input.afterSequence !== undefined) {
                const needsRestore = yield* archive
                  .needsRestoreForResume(input.threadId, input.afterSequence)
                  .pipe(
                    Effect.mapError(
                      (cause) =>
                        new OrchestrationV2GetThreadProjectionError({
                          threadId: input.threadId,
                          message: `Failed to inspect archived thread ${input.threadId}`,
                          cause,
                        }),
                    ),
                  );
                if (needsRestore) return yield* snapshotThenLive();
                const highWater = yield* applicationEvents.latestAgentSequence(input.threadId).pipe(
                  Effect.mapError(
                    (cause) =>
                      new OrchestrationV2GetThreadProjectionError({
                        threadId: input.threadId,
                        message: `Failed to prepare orchestration V2 thread ${input.threadId} replay`,
                        cause,
                      }),
                  ),
                );
                if (input.afterSequence > highWater) {
                  return yield* snapshotThenLive();
                }
                const stats = yield* applicationEvents
                  .getAgentReplayStats({
                    threadId: input.threadId,
                    afterSequence: input.afterSequence,
                    throughSequence: highWater,
                    maxEvents: THREAD_RESUME_MAX_REPLAY_EVENTS,
                  })
                  .pipe(
                    Effect.mapError(
                      (cause) =>
                        new OrchestrationV2GetThreadProjectionError({
                          threadId: input.threadId,
                          message: `Failed to measure orchestration V2 thread ${input.threadId} replay`,
                          cause,
                        }),
                    ),
                  );
                // Bound stored and projected payload bytes separately; neither bounds process memory.
                if (
                  stats.eventCount > THREAD_RESUME_MAX_REPLAY_EVENTS ||
                  !isThreadReplayRawPayloadSafe(stats.rawPayloadBytes)
                ) {
                  return yield* snapshotThenLive();
                }
                if (stats.hasCreateEvent) {
                  const shell = yield* threadManagement.getThreadShell(input.threadId).pipe(
                    Effect.mapError(
                      (cause) =>
                        new OrchestrationV2GetThreadProjectionError({
                          threadId: input.threadId,
                          message: `Failed to locate recreated orchestration V2 thread ${input.threadId}`,
                          cause,
                        }),
                    ),
                  );
                  // Retained creation events may describe deleted threads; replace replay only if a snapshot exists.
                  if (shell !== null) return yield* snapshotThenLive();
                }
                const replayed = yield* loadReplayThrough(input.afterSequence, highWater);
                const deletion = replayed.findLastIndex(
                  (item) => item.event.type === "thread.deleted",
                );
                const replay = coalesceLiveUpdatedEvents(
                  deletion === -1 ? replayed : replayed.slice(deletion),
                );
                if (
                  input.acceptCompactVisits !== true &&
                  replay.some(({ event }) => event.type === "thread.visit-recorded")
                )
                  return yield* snapshotThenLive();
                const plan = decideThreadResume({
                  afterSequence: input.afterSequence,
                  highWater,
                  replayEventCount: replay.length,
                  replayEncodedBytes: threadReplayEncodedBytes(replay),
                });
                if (plan.mode === "snapshot") {
                  return yield* snapshotThenLive();
                }
                return withLiveDedupe(
                  Stream.concat(
                    Stream.concat(rpcInitialItems(replay), completionMarker),
                    eventStreamFrom(highWater),
                  ),
                );
              }

              return yield* snapshotThenLive();
            }),
          )
          .pipe(Effect.raceFirst(buffered.failed));
      }),
    ).pipe(
      Stream.mapError((cause) =>
        cause._tag === "OrchestrationV2GetThreadProjectionError"
          ? cause
          : new OrchestrationV2GetThreadProjectionError({
              threadId: input.threadId,
              message: `Failed while streaming orchestration V2 thread ${input.threadId}`,
              cause,
            }),
      ),
    );
  },
);
