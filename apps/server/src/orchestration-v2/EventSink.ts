import { guardLostToolEvents } from "./goat/GuardLostToolEvents.ts";
import { initializeAttemptDelivery, withAttemptDeliveryEvent } from "./AttemptInputDelivery.ts";
import { makeCommandEventAppender } from "./AtomicLaunchReceipt.ts";
import { makeEventSinkComparePayloadWrites } from "./EventSinkComparePayload.ts";
import { makeEventJournalCatchUp, makeEventJournalTail } from "./eventJournalTail.ts";
import { makeDelegatedCompletionUpdater } from "./goat/DelegatedCompletionMerge.ts";
import { makeScheduledTaskAppender as makeTaskAppender } from "./ScheduledTaskCompletionBatch.ts";
import * as ScheduledTaskRuns from "../scheduledTasks/ScheduledTaskRuns.ts";
import { makeCloudResultItemGuard } from "./CloudResultItemGuard.ts";
import { makeChannelWorkerCommitGuard } from "../channels/channelWorkerReleaseAuthority.ts";
import {
  CommandId,
  OrchestrationV2ProviderThreadJson,
  OrchestrationV2DomainEvent,
  OrchestrationV2StoredEvent,
  RuntimeRequestId,
  NodeId,
} from "@goat/contracts";
import * as Context from "effect/Context";
import { recordBotHandoffAttention } from "../channels/channelBotAttention.ts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PubSub from "effect/PubSub";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as SqlClient from "effect/sql/SqlClient";
import * as EventSinkBatch from "./EventSinkBatch.ts";
import { SkipThreadArchiveRestore } from "./ThreadArchiveGate.ts";
import { makeThreadLivePubSub } from "./ThreadLivePubSub.ts";
import {
  EventSinkWriteError,
  EventSinkStreamError,
  type EventSinkV2Shape,
} from "./EventSinkShape.ts";
import { stampComputerUseStop } from "./goat/StampComputerUseStop.ts";
import { replayAndBufferProjectedLiveEvents } from "./LiveStreamBudget.ts";
import { projectStoredEventForWire } from "./WireProjection.ts";
import { makeRunOutcomeRecorder, type RunOutcome } from "./RunMetrics.ts";

import * as CommandReceiptStore from "./CommandReceiptStore.ts";
import * as EffectOutbox from "./EffectOutbox.ts";
import * as EventStore from "./EventStore.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import * as ProjectStore from "./ProjectStore.ts";
import * as TurnItemPositionStore from "./TurnItemPositionStore.ts";

const decodeProviderThreadPayload = Schema.decodeUnknownEffect(
  Schema.fromJsonString(OrchestrationV2ProviderThreadJson),
);

export {
  EventSinkStreamError,
  EventSinkV2Error,
  EventSinkWriteError,
  type EventSinkV2Shape,
} from "./EventSinkShape.ts";

export class EventSinkV2 extends Context.Service<EventSinkV2, EventSinkV2Shape>()(
  "goat/orchestration-v2/EventSink/EventSinkV2",
) {}

const layerBase: Layer.Layer<
  EventSinkV2,
  never,
  | CommandReceiptStore.CommandReceiptStoreV2
  | EffectOutbox.EffectOutboxV2
  | EventStore.EventStoreV2
  | ProjectionStore.ProjectionStoreV2
  | ProjectStore.ProjectStoreV2
  | SqlClient.SqlClient
  | ScheduledTaskRuns.ScheduledTaskRuns
  | TurnItemPositionStore.TurnItemPositionStoreV2
> = Layer.effect(
  EventSinkV2,
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    const guardChannelWorkerRelease = yield* makeChannelWorkerCommitGuard();
    const scheduledRuns = yield* ScheduledTaskRuns.ScheduledTaskRuns;
    type CommitOutcomes = {
      readonly runs: ReadonlyArray<RunOutcome>;
      readonly scheduledChanged: boolean;
    };
    const emptyOutcomes: CommitOutcomes = { runs: [], scheduledChanged: false };
    const commandReceipts = yield* CommandReceiptStore.CommandReceiptStoreV2;
    const effectOutbox = yield* EffectOutbox.EffectOutboxV2;
    const eventStore = yield* EventStore.EventStoreV2;
    const projectionStore = yield* ProjectionStore.ProjectionStoreV2;
    const projectStore = yield* ProjectStore.ProjectStoreV2;
    const turnItemPositions = yield* TurnItemPositionStore.TurnItemPositionStoreV2;
    const journal = yield* makeEventJournalTail;
    const liveEvents = yield* PubSub.unbounded<OrchestrationV2StoredEvent>();
    const liveEventsByType = new Map<
      OrchestrationV2DomainEvent["type"],
      PubSub.PubSub<OrchestrationV2StoredEvent>
    >();
    const liveEventsByThread = makeThreadLivePubSub();
    const publishLiveEvents =
      /* This helper runs for individual orchestration events; the enclosing operation owns the span. */
      Effect.fnUntraced(function* (events: ReadonlyArray<OrchestrationV2StoredEvent>) {
        yield* journal.publish(events);
        yield* PubSub.publishAll(liveEvents, events);
        for (const [type, pubsub] of liveEventsByType) {
          yield* PubSub.publishAll(
            pubsub,
            events.filter((stored) => stored.event.type === type),
          );
        }
        yield* liveEventsByThread.publish(events);
      });
    const runOutcomes = makeRunOutcomeRecorder((threadId) =>
      // One payload row; unlike the shell, it still resolves a deleted child thread.
      projectionStore.getThread(threadId).pipe(
        Effect.provideService(SkipThreadArchiveRestore, true),
        Effect.map((thread) => thread.lineage.relationshipToParent === "subagent"),
      ),
    );
    // Recorded before publication, so an interrupted publish cannot lose a committed outcome.
    const publishStoredEvents = (
      events: ReadonlyArray<OrchestrationV2StoredEvent>,
      outcomes: CommitOutcomes,
    ) =>
      runOutcomes
        .record(outcomes.runs)
        .pipe(
          Effect.andThen(outcomes.scheduledChanged ? scheduledRuns.publish : Effect.void),
          Effect.andThen(eventStore.publishCommitted(events)),
          Effect.andThen(publishLiveEvents(events)),
        );

    const batch = yield* EventSinkBatch.make(
      (cause) => new EventSinkWriteError({ eventCount: 0, cause }),
    );
    const commitThenPublish = batch.commitThenPublish;

    // A user can answer after terminal normalization reads the pending request.
    // Recheck inside the write transaction so stale cleanup cannot erase answers.
    const guardUserInputCancellations =
      /* This helper runs for individual orchestration events; the enclosing operation owns the span. */
      Effect.fnUntraced(function* (events: ReadonlyArray<OrchestrationV2DomainEvent>) {
        const staleRequests = new Set<RuntimeRequestId>();
        const staleNodes = new Set<NodeId>();
        for (const event of events) {
          if (
            event.type !== "runtime-request.updated" ||
            event.payload.kind !== "user_input" ||
            event.payload.status !== "cancelled"
          )
            continue;
          const current = yield* projectionStore.getRuntimeRequest(
            event.threadId,
            event.payload.id,
          );
          if (
            current?.status !== "pending" ||
            current.kind !== "user_input" ||
            current.providerTurnId !== event.payload.providerTurnId ||
            current.responseCapability.type === "message"
          ) {
            staleRequests.add(event.payload.id);
            staleNodes.add(event.payload.nodeId);
          }
        }
        return events.filter((event) => {
          switch (event.type) {
            case "runtime-request.updated":
              return event.payload.status !== "cancelled" || !staleRequests.has(event.payload.id);
            case "node.updated":
              return event.payload.status !== "cancelled" || !staleNodes.has(event.payload.id);
            case "turn-item.updated":
              return (
                event.payload.type !== "user_input_request" ||
                event.payload.status !== "cancelled" ||
                !staleRequests.has(event.payload.requestId)
              );
            default:
              return true;
          }
        });
      });

    const guardCloudResultItems = makeCloudResultItemGuard((threadId, runId) =>
      projectionStore.getThreadRecords(threadId, ["turnItems"], {
        turnItemRunId: runId,
        turnItemTypes: ["assistant_message"],
      }),
    );

    const normalizeEvents = (events: ReadonlyArray<OrchestrationV2DomainEvent>) => {
      const runOrdinals = new Map(
        events.flatMap((event) =>
          event.type === "run.created" || event.type === "run.updated"
            ? [[event.payload.id, event.payload.ordinal] as const]
            : [],
        ),
      );
      return guardCloudResultItems(events).pipe(
        Effect.flatMap((guarded) =>
          Effect.forEach(
            guarded,
            (event): Effect.Effect<OrchestrationV2DomainEvent, unknown> =>
              event.type === "turn-item.updated"
                ? turnItemPositions
                    .normalize(
                      event.payload,
                      event.payload.runId === null
                        ? undefined
                        : runOrdinals.get(event.payload.runId),
                    )
                    .pipe(Effect.map((payload) => ({ ...event, payload })))
                : Effect.succeed(initializeAttemptDelivery(event)),
            { concurrency: 1 },
          ),
        ),
      );
    };

    const appendStagedEvents = makeTaskAppender(sql, eventStore, projectionStore, scheduledRuns);
    const appendCommandEvents = makeCommandEventAppender(appendStagedEvents, commandReceipts);

    const applyStoredEvents =
      /* This helper runs for individual orchestration events; the enclosing operation owns the span. */
      Effect.fnUntraced(function* (storedEvents: ReadonlyArray<OrchestrationV2StoredEvent>) {
        const sequence = storedEvents.at(-1)?.sequence;
        if (sequence !== undefined) {
          const now = DateTime.formatIso(yield* DateTime.now);
          yield* sql`
            INSERT INTO orchestration_v2_projection_metadata (
              projection_name,
              schema_version,
              last_sequence,
              updated_at
            )
            VALUES (
              'thread-projections',
              ${ProjectionStore.ORCHESTRATION_V2_PROJECTION_SCHEMA_VERSION},
              ${sequence},
              ${now}
            )
            ON CONFLICT(projection_name)
            DO UPDATE SET
              schema_version = excluded.schema_version,
              last_sequence = excluded.last_sequence,
              updated_at = excluded.updated_at
          `;
        }
        yield* recordBotHandoffAttention(sql, storedEvents);
        // Read lineage here, on the connection this transaction holds; see makeRunOutcomeRecorder.
        return {
          runs: yield* runOutcomes.prepare(storedEvents),
          scheduledChanged: yield* scheduledRuns.record(storedEvents),
        } satisfies CommitOutcomes;
      });

    const writeCloudTaskMetadataEffect = Effect.fn(
      "orchestrationV2.EventSink.writeCloudTaskMetadata",
    )(function* (input: Parameters<EventSinkV2Shape["writeCloudTaskMetadata"]>[0]) {
      yield* commitThenPublish(
        Effect.gen(function* () {
          const rows = yield* sql<{
            readonly payload_json: string;
            readonly active_attempt_id: string | null;
            readonly run_status: string;
          }>`
              SELECT p.payload_json,
                json_extract(r.payload_json, '$.activeAttemptId') AS active_attempt_id,
                r.status AS run_status
              FROM orchestration_v2_projection_provider_threads p
              JOIN orchestration_v2_projection_runs r
                ON r.thread_id = p.thread_id AND r.run_id = ${input.runId}
                  AND r.provider_thread_id = p.provider_thread_id
                  AND r.provider_instance_id = ${input.providerInstanceId}
                  AND r.ordinal = ${input.expectedLastRunOrdinal}
              WHERE p.provider_thread_id = ${input.providerThreadId}
                AND p.thread_id = ${input.threadId}
                AND p.last_run_ordinal = ${input.expectedLastRunOrdinal}
                AND json_extract(r.payload_json, '$.rootNodeId') IS NOT NULL
                AND NOT EXISTS (
                  SELECT 1 FROM orchestration_v2_projection_runs newer
                  WHERE newer.thread_id = p.thread_id
                    AND newer.ordinal > r.ordinal AND newer.status <> 'rolled_back'
                )
              LIMIT 1
            `;
          const row = rows[0];
          if (
            !row ||
            row.active_attempt_id !== input.activeAttemptId ||
            !["completed", "interrupted", "failed", "cancelled"].includes(row.run_status)
          )
            return { committed: [], outcomes: emptyOutcomes };
          const latest = yield* decodeProviderThreadPayload(row.payload_json);
          if (
            !latest.cloudTask ||
            latest.ownerNodeId !== null ||
            latest.appThreadId !== input.threadId ||
            latest.providerSessionId !== input.providerSessionId ||
            latest.providerInstanceId !== input.providerInstanceId ||
            latest.nativeThreadRef?.nativeId !== input.nativeId
          )
            return { committed: [], outcomes: emptyOutcomes };
          // Whitelist fields so a stale observer cannot replace the finalized task snapshot.
          const patch: { url?: string; title?: string; progress?: string } = {};
          if (typeof input.metadata.title === "string")
            patch.title = input.metadata.title.slice(0, 512);
          if (typeof input.metadata.progress === "string")
            patch.progress = input.metadata.progress.slice(0, 2000);
          if (typeof input.metadata.url === "string" && input.metadata.url.length <= 2048) {
            try {
              const url = new URL(input.metadata.url);
              if (["https:", "http:"].includes(url.protocol) && !url.username && !url.password) {
                patch.url = url.href;
              }
            } catch {
              // Keep the saved link when late metadata has no usable URL.
            }
          }
          if (
            Object.entries(patch).every(
              ([key, value]) => latest.cloudTask?.[key as keyof typeof patch] === value,
            )
          )
            return { committed: [], outcomes: emptyOutcomes };
          const now = yield* DateTime.now;
          const stored = yield* appendStagedEvents({
            events: yield* normalizeEvents([
              {
                id: input.eventId,
                type: "provider-thread.updated",
                threadId: input.threadId,
                runId: input.runId,
                providerInstanceId: input.providerInstanceId,
                occurredAt: now,
                payload: {
                  ...latest,
                  updatedAt: now,
                  cloudTask: { ...latest.cloudTask, ...patch, updatedAt: DateTime.formatIso(now) },
                },
              },
            ]),
          });
          const outcomes = yield* applyStoredEvents(stored);
          return { committed: stored, outcomes };
        }),
        ({ committed, outcomes }) => publishStoredEvents(committed, outcomes),
      );
    });

    const updateDelegatedCompletion = makeDelegatedCompletionUpdater(projectionStore);
    const updateDelegatedCompletionOnly: typeof updateDelegatedCompletion = (...args) =>
      updateDelegatedCompletion(...args).pipe(
        Effect.provideService(SkipThreadArchiveRestore, true),
      );

    const writeEffect = Effect.fn("orchestrationV2.EventSink.write")(function* (
      input: Parameters<EventSinkV2Shape["writeWithEffects"]>[0],
    ) {
      yield* Effect.annotateCurrentSpan({
        "orchestration_v2.command_id": input.commandId ?? null,
        "orchestration_v2.event_count": input.events.length,
        "orchestration_v2.thread_id": input.events[0]?.threadId ?? null,
      });

      const { committed } = yield* commitThenPublish(
        Effect.gen(function* () {
          // Check ownership in the same transaction that claims the native session.
          const imported = input.unlessNativeThreadOwned;
          if (imported?.nativeThreadRef != null) {
            const owners = yield* sql`
              SELECT provider_thread_id
              FROM orchestration_v2_projection_provider_threads
              WHERE driver = ${imported.driver}
                AND provider_instance_id = ${imported.providerInstanceId}
                AND thread_id IS NOT ${imported.appThreadId}
                AND json_extract(payload_json, '$.nativeThreadRef.nativeId') = ${imported.nativeThreadRef.nativeId}
              LIMIT 1
            `;
            if (owners.length > 0) return { committed: [], outcomes: emptyOutcomes };
          }
          // Checkpoint capture can finish after a cohort writer reads its parent run.
          // Merge in this transaction so the event log and projection keep that completion.
          const events = input.updateDelegatedCompletionOnly
            ? yield* updateDelegatedCompletionOnly(input.events, () => true)
            : input.events;
          const normalized = yield* normalizeEvents(
            input.guardPendingUserInputCancellations === true
              ? yield* guardUserInputCancellations(events)
              : events,
          );
          const committed = yield* appendStagedEvents({
            ...(input.commandId === undefined ? {} : { commandId: input.commandId }),
            events: normalized,
          });
          const outcomes = yield* applyStoredEvents(committed);
          yield* effectOutbox.enqueue(input.effects);
          return { committed, outcomes };
        }).pipe(Effect.withTracerEnabled(false)),
        ({ committed, outcomes }) =>
          Effect.gen(function* () {
            if (input.effects.length > 0) {
              yield* effectOutbox.notifyAvailable(input.effects.length);
            }
            yield* publishStoredEvents(committed, outcomes);
          }),
      );
      return committed;
    });

    const writeIfRunCurrentEffect = Effect.fn("orchestrationV2.EventSink.writeIfRunCurrent")(
      function* (input: Parameters<EventSinkV2Shape["writeIfRunCurrent"]>[0]) {
        yield* Effect.annotateCurrentSpan({
          "orchestration_v2.command_id": input.commandId ?? null,
          "orchestration_v2.event_count": input.events.length,
          "orchestration_v2.run_id": input.runId,
          "orchestration_v2.thread_id": input.threadId,
        });

        return yield* commitThenPublish(
          Effect.gen(function* () {
            const rows = yield* sql<{
              readonly status: string;
              readonly active_attempt_id: string | null;
            }>`
            SELECT
              status,
              json_extract(payload_json, '$.activeAttemptId') AS active_attempt_id
            FROM orchestration_v2_projection_runs
            WHERE run_id = ${input.runId}
              AND thread_id = ${input.threadId}
            LIMIT 1
          `;
            const current = rows[0];
            if (
              current === undefined ||
              current.status !== input.expectedStatus ||
              current.active_attempt_id !== input.activeAttemptId
            ) {
              return {
                committed: false as const,
                storedEvents: [] as ReadonlyArray<OrchestrationV2StoredEvent>,
              };
            }

            if (input.unlessInterruptRequested !== undefined) {
              const { requestId, resultId } = input.unlessInterruptRequested;
              const pending = yield* sql<{ readonly pending: number }>`
                SELECT EXISTS (SELECT 1 FROM orchestration_v2_projection_turn_items
                  WHERE thread_id = ${input.threadId} AND turn_item_id = ${requestId})
                AND NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_turn_items
                  WHERE thread_id = ${input.threadId} AND turn_item_id = ${resultId}) AS pending
              `;
              if (pending[0]?.pending === 1) {
                return {
                  committed: false as const,
                  storedEvents: [] as ReadonlyArray<OrchestrationV2StoredEvent>,
                };
              }
            }

            const events =
              input.guardPendingUserInputCancellations === true
                ? yield* guardUserInputCancellations(input.events)
                : yield* withAttemptDeliveryEvent(sql, input);
            const normalized = yield* normalizeEvents(
              input.expectedTurnItems === undefined
                ? events
                : yield* guardLostToolEvents(sql, events, input.expectedTurnItems),
            );
            const storedEvents = yield* appendStagedEvents({
              ...(input.commandId === undefined ? {} : { commandId: input.commandId }),
              events: normalized,
            });
            const outcomes = yield* applyStoredEvents(storedEvents);
            yield* effectOutbox.enqueue(input.effects ?? []);
            return { committed: true as const, storedEvents, outcomes };
          }),
          (result) =>
            Effect.gen(function* () {
              if (!result.committed) return;
              if (input.effects !== undefined && input.effects.length > 0) {
                yield* effectOutbox.notifyAvailable(input.effects.length);
              }
              yield* publishStoredEvents(result.storedEvents, result.outcomes);
            }),
        );
      },
    );

    const writeIfProviderThreadOwnerEffect = Effect.fn(
      "orchestrationV2.EventSink.writeIfProviderThreadOwner",
    )(function* (input: Parameters<EventSinkV2Shape["writeIfProviderThreadOwner"]>[0]) {
      yield* Effect.annotateCurrentSpan({
        "orchestration_v2.command_id": input.commandId ?? null,
        "orchestration_v2.event_count": input.events.length,
        "orchestration_v2.provider_thread_id": input.providerThreadId,
        "orchestration_v2.run_id": input.runId,
        "orchestration_v2.active_attempt_id": input.activeAttemptId,
        "orchestration_v2.expected_last_run_ordinal": input.expectedLastRunOrdinal,
      });

      return yield* commitThenPublish(
        Effect.gen(function* () {
          const rows = yield* sql<{
            readonly active_attempt_id: string | null;
            readonly last_run_ordinal: number | null;
          }>`
            SELECT
              json_extract(r.payload_json, '$.activeAttemptId') AS active_attempt_id,
              p.last_run_ordinal
            FROM orchestration_v2_projection_provider_threads p
            JOIN orchestration_v2_projection_runs r
              ON r.run_id = ${input.runId}
             AND r.thread_id = p.thread_id
            WHERE p.provider_thread_id = ${input.providerThreadId}
            LIMIT 1
          `;
          const current = rows[0];
          if (
            current === undefined ||
            current.active_attempt_id !== input.activeAttemptId ||
            current.last_run_ordinal !== input.expectedLastRunOrdinal
          ) {
            return {
              committed: false as const,
              storedEvents: [] as ReadonlyArray<OrchestrationV2StoredEvent>,
            };
          }

          const normalized = yield* normalizeEvents(
            input.guardPendingUserInputCancellations === true
              ? yield* guardUserInputCancellations(input.events)
              : input.events,
          );
          const storedEvents = yield* appendStagedEvents({
            ...(input.commandId === undefined ? {} : { commandId: input.commandId }),
            events: normalized,
          });
          const outcomes = yield* applyStoredEvents(storedEvents);
          return { committed: true as const, storedEvents, outcomes };
        }),
        (result) =>
          result.committed
            ? publishStoredEvents(result.storedEvents, result.outcomes)
            : Effect.void,
      );
    });

    // Appends the events only if the stored payload still matches, in one transaction.
    const writeIfStoredPayloadMatches = <E>(
      readStoredPayload: Effect.Effect<ReadonlyArray<{ readonly payload_json: string }>, E>,
      expectedJson: string,
      events: ReadonlyArray<OrchestrationV2DomainEvent>,
    ) =>
      commitThenPublish(
        Effect.gen(function* () {
          const rows = yield* readStoredPayload;
          if (rows[0]?.payload_json !== expectedJson) {
            return {
              committed: false as const,
              storedEvents: [] as ReadonlyArray<OrchestrationV2StoredEvent>,
            };
          }

          const normalized = yield* normalizeEvents(events);
          const storedEvents = yield* appendStagedEvents({ events: normalized });
          const outcomes = yield* applyStoredEvents(storedEvents);
          return { committed: true as const, storedEvents, outcomes };
        }),
        (result) =>
          result.committed
            ? publishStoredEvents(result.storedEvents, result.outcomes)
            : Effect.void,
      );

    const comparePayloadWrites = makeEventSinkComparePayloadWrites(sql, (read, expected, events) =>
      writeIfStoredPayloadMatches(read, expected, events).pipe(
        Effect.mapError((cause) => new EventSinkWriteError({ eventCount: events.length, cause })),
      ),
    );

    const existingCommandResult =
      /* This helper runs for individual orchestration events; the enclosing operation owns the span. */
      Effect.fnUntraced(function* (commandId: CommandId) {
        const existing = yield* commandReceipts.getByCommandId(commandId);
        if (Option.isNone(existing)) {
          return yield* Effect.die(
            new Error(`Command receipt ${commandId} disappeared during its transaction.`),
          );
        }
        const storedEvents = yield* eventStore.readByCommandId({ commandId }).pipe(
          Stream.runCollect,
          Effect.map((events): ReadonlyArray<OrchestrationV2StoredEvent> => Array.from(events)),
        );
        return { receipt: existing.value, storedEvents };
      });

    const commitCommandEffect = Effect.fn("orchestrationV2.EventSink.commitCommand")(function* (
      input: Parameters<EventSinkV2Shape["commitCommand"]>[0],
    ) {
      const result = yield* commitThenPublish(
        Effect.gen(function* () {
          const reserved = yield* commandReceipts.insertIfAbsent({
            commandId: input.commandId,
            threadId: input.threadId,
            commandType: input.commandType,
            acceptedAt: input.acceptedAt,
            resultSequence: 0,
            status: "accepted",
            error: null,
          });
          if (!reserved) {
            const existing = yield* existingCommandResult(input.commandId);
            return { ...existing, committed: false as const, cancelledEffectIds: [] };
          }

          // A deleted source cannot gain a fork after its checkpoint refs become eligible for cleanup.
          if (input.commandType === "thread.fork") {
            for (const event of input.events) {
              if (event.type !== "thread.created" || event.payload.forkedFrom?.type !== "run")
                continue;
              const sourceId = event.payload.forkedFrom.threadId;
              const source =
                yield* sql`SELECT 1 FROM orchestration_v2_projection_threads WHERE thread_id = ${sourceId} AND deleted_at IS NULL`;
              if (source.length === 0) {
                const receipt: CommandReceiptStore.CommandReceiptV2 = {
                  commandId: input.commandId,
                  threadId: input.threadId,
                  commandType: input.commandType,
                  acceptedAt: input.acceptedAt,
                  resultSequence: yield* eventStore.latestSequence({ threadId: input.threadId }),
                  status: "rejected",
                  error: "Cannot fork a missing or deleted thread.",
                };
                yield* commandReceipts.upsert(receipt);
                return {
                  receipt,
                  storedEvents: [],
                  committed: false as const,
                  cancelledEffectIds: [],
                };
              }
            }
          }

          const runId = input.updateDelegatedCompletionOnlyRunId;
          const normalized = yield* normalizeEvents(
            runId === undefined
              ? input.events
              : yield* updateDelegatedCompletionOnly(input.events, (id) => id === runId),
          );
          const storedEvents = yield* appendCommandEvents(input, normalized);
          let sequence = storedEvents.at(-1)?.sequence;
          if (
            sequence === undefined &&
            input.allowEffectOnly === true &&
            input.effects.length > 0
          ) {
            // Effect-only commits (recovery, or a Stop that changes nothing but still queues the
            // stop of its delegated tasks) observe the current thread high-water mark. The receipt
            // and outbox still commit together, and retries reuse this receipt without enqueueing.
            sequence = yield* eventStore.latestSequence({ threadId: input.threadId });
          }
          if (sequence === undefined) {
            return yield* Effect.die(
              new Error(`Command ${input.commandId} produced no orchestration events.`),
            );
          }
          const outcomes = yield* applyStoredEvents(storedEvents);
          if (input.guard !== undefined) yield* input.guard(storedEvents);
          yield* guardChannelWorkerRelease(input);
          yield* effectOutbox.enqueue(yield* stampComputerUseStop(input.effects, eventStore));
          const receipt: CommandReceiptStore.CommandReceiptV2 = {
            commandId: input.commandId,
            threadId: input.threadId,
            commandType: input.commandType,
            acceptedAt: input.acceptedAt,
            resultSequence: sequence,
            status: "accepted",
            error: null,
          };
          yield* commandReceipts.upsert(receipt);
          const cancelledEffectIds =
            input.cancelUnsettledEffects === undefined
              ? []
              : yield* effectOutbox.cancelUnsettled({
                  threadId: input.threadId,
                  ...input.cancelUnsettledEffects,
                });
          return { receipt, storedEvents, outcomes, committed: true as const, cancelledEffectIds };
        }),
        (result) =>
          Effect.gen(function* () {
            yield* effectOutbox.signalCancellations(result.cancelledEffectIds);
            if (result.committed && input.effects.length > 0) {
              yield* effectOutbox.notifyAvailable(input.effects.length);
            }
            if (result.committed) yield* publishStoredEvents(result.storedEvents, result.outcomes);
          }),
      );
      return {
        receipt: result.receipt,
        storedEvents: result.storedEvents,
        committed: result.committed,
        cancelledEffectCount: result.cancelledEffectIds.length,
      };
    });

    const commitRejectedCommandEffect = Effect.fn(
      "orchestrationV2.EventSink.commitRejectedCommand",
    )(function* (input: Parameters<EventSinkV2Shape["commitRejectedCommand"]>[0]) {
      return yield* sql.withTransaction(
        Effect.gen(function* () {
          const sequence = yield* eventStore.latestSequence({ threadId: input.threadId });
          const receipt: CommandReceiptStore.CommandReceiptV2 = {
            commandId: input.commandId,
            threadId: input.threadId,
            commandType: input.commandType,
            acceptedAt: input.rejectedAt,
            resultSequence: sequence,
            status: "rejected",
            error: input.error,
          };
          const inserted = yield* commandReceipts.insertIfAbsent(receipt);
          if (inserted) {
            return receipt;
          }
          const existing = yield* commandReceipts.getByCommandId(input.commandId);
          return Option.getOrElse(existing, () => receipt);
        }),
      );
    });

    const existingProjectReceipt = (commandId: CommandId) =>
      commandReceipts.getProjectByCommandId(commandId).pipe(
        Effect.flatMap(
          Option.match({
            onNone: () =>
              Effect.fail(`Command ${commandId} was already used by a thread command.` as const),
            onSome: Effect.succeed,
          }),
        ),
      );

    const commitProjectCommandEffect = Effect.fn("orchestrationV2.EventSink.commitProjectCommand")(
      function* (input: Parameters<EventSinkV2Shape["commitProjectCommand"]>[0]) {
        const result = yield* commitThenPublish(
          Effect.gen(function* () {
            const reserved: CommandReceiptStore.ProjectCommandReceiptV2 = {
              commandId: input.commandId,
              projectId: input.projectId,
              commandType: input.commandType,
              acceptedAt: input.acceptedAt,
              resultSequence: 0,
              status: "accepted",
              error: null,
            };
            if (!(yield* commandReceipts.insertIfAbsent(reserved))) {
              return { receipt: yield* existingProjectReceipt(input.commandId), event: undefined };
            }
            const event = yield* eventStore.appendProjectEvent(input.event);
            yield* projectStore.apply(event);
            const receipt = { ...reserved, resultSequence: event.sequence };
            yield* commandReceipts.upsert(receipt);
            return { receipt, event };
          }),
          (result) =>
            result.event === undefined ? Effect.void : eventStore.publishCommitted([result.event]),
        );
        return { receipt: result.receipt, committed: result.event !== undefined };
      },
    );

    const commitRejectedProjectCommandEffect = Effect.fn(
      "orchestrationV2.EventSink.commitRejectedProjectCommand",
    )(function* (input: Parameters<EventSinkV2Shape["commitRejectedProjectCommand"]>[0]) {
      return yield* sql.withTransaction(
        Effect.gen(function* () {
          const receipt: CommandReceiptStore.ProjectCommandReceiptV2 = {
            commandId: input.commandId,
            projectId: input.projectId,
            commandType: input.commandType,
            acceptedAt: input.rejectedAt,
            resultSequence: yield* eventStore.latestApplicationSequence,
            status: "rejected",
            error: input.error,
          };
          return (yield* commandReceipts.insertIfAbsent(receipt))
            ? receipt
            : yield* existingProjectReceipt(input.commandId);
        }),
      );
    });

    const catchUp = makeEventJournalCatchUp(eventStore);
    const stream = (input?: Parameters<EventSinkV2Shape["stream"]>[0]) => {
      const afterSequence = input?.afterSequence ?? 0;
      const matches = (stored: OrchestrationV2StoredEvent) =>
        (input?.threadId === undefined || stored.event.threadId === input.threadId) &&
        (input?.eventType === undefined || stored.event.type === input.eventType) &&
        (input?.eventTypes === undefined || input.eventTypes.includes(stored.event.type));
      const replayRange = (afterSequence: number, throughSequence: number) =>
        catchUp({
          afterSequence,
          throughSequence,
          ...(input?.threadId === undefined ? {} : { threadId: input.threadId }),
          ...(input?.eventType === undefined ? {} : { eventType: input.eventType }),
          ...(input?.eventTypes === undefined ? {} : { eventTypes: input.eventTypes }),
        }).pipe(Stream.filter(matches));
      const replay = (through: number) => replayRange(afterSequence, through);
      if (input?.throughSequence !== undefined) return replay(input.throughSequence);
      if (input?.journal === true)
        return journal.stream({
          afterSequence,
          eventTypes: input.eventType === undefined ? input.eventTypes : [input.eventType],
          latestSequence: eventStore.latestSequence(),
          onSubscribed: input.onSubscribed,
          replay: replayRange,
        });
      return Stream.unwrap(
        Effect.gen(function* () {
          let pubsub = liveEvents;
          if (input?.liveOnly === true && input.threadId !== undefined) {
            pubsub = yield* liveEventsByThread.acquire(input.threadId);
          } else if (input?.eventType !== undefined) {
            const existing = liveEventsByType.get(input.eventType);
            if (existing !== undefined) {
              pubsub = existing;
            } else {
              const created = yield* PubSub.unbounded<OrchestrationV2StoredEvent>();
              pubsub = liveEventsByType.get(input.eventType) ?? created;
              liveEventsByType.set(input.eventType, pubsub);
            }
          }
          if (input?.bounded === true) {
            return replayAndBufferProjectedLiveEvents({
              subscribe: PubSub.subscribe(pubsub),
              latestSequence: input.liveOnly ? Effect.succeed(0) : eventStore.latestSequence(),
              afterSequence,
              filter: matches,
              replay: input.liveOnly ? () => Stream.empty : replay,
              project: projectStoredEventForWire,
              ...(input.onReady === undefined ? {} : { onReady: input.onReady }),
            });
          }
          const subscription = yield* PubSub.subscribe(pubsub);
          const highWater = yield* eventStore.latestSequence();
          if (input?.onSubscribed !== undefined) yield* input.onSubscribed;
          const live = Stream.fromSubscription(subscription).pipe(
            Stream.filter((stored) => stored.sequence > Math.max(highWater, afterSequence)),
            Stream.filter(matches),
          );
          return Stream.concat(replay(highWater), live);
        }),
      );
    };

    return EventSinkV2.of({
      ...batch.service,
      write: (input) =>
        writeEffect({ ...input, effects: [] }).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkWriteError({
                eventCount: input.events.length,
                ...(input.commandId === undefined ? {} : { commandId: input.commandId }),
                cause,
              }),
          ),
        ),
      writeWithEffects: (input) =>
        writeEffect(input).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkWriteError({
                eventCount: input.events.length,
                ...(input.commandId === undefined ? {} : { commandId: input.commandId }),
                cause,
              }),
          ),
        ),
      writeCloudTaskMetadata: (input) =>
        writeCloudTaskMetadataEffect(input).pipe(
          Effect.mapError((cause) => new EventSinkWriteError({ eventCount: 1, cause })),
        ),
      writeIfRunCurrent: (input) =>
        writeIfRunCurrentEffect(input).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkWriteError({
                eventCount: input.events.length,
                ...(input.commandId === undefined ? {} : { commandId: input.commandId }),
                cause,
              }),
          ),
        ),
      writeIfProviderThreadOwner: (input) =>
        writeIfProviderThreadOwnerEffect(input).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkWriteError({
                eventCount: input.events.length,
                ...(input.commandId === undefined ? {} : { commandId: input.commandId }),
                cause,
              }),
          ),
        ),
      ...comparePayloadWrites,
      commitCommand: (input) =>
        commitCommandEffect(input).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkWriteError({
                commandId: input.commandId,
                eventCount: input.events.length,
                cause,
              }),
          ),
        ),
      commitRejectedCommand: (input) =>
        commitRejectedCommandEffect(input).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkWriteError({
                commandId: input.commandId,
                eventCount: 0,
                cause,
              }),
          ),
        ),
      commitProjectCommand: (input) =>
        commitProjectCommandEffect(input).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkWriteError({ commandId: input.commandId, eventCount: 1, cause }),
          ),
        ),
      commitRejectedProjectCommand: (input) =>
        commitRejectedProjectCommandEffect(input).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkWriteError({ commandId: input.commandId, eventCount: 0, cause }),
          ),
        ),
      stream: (input) =>
        stream(input).pipe(
          Stream.mapError(
            (cause) =>
              new EventSinkStreamError({
                ...(input?.threadId === undefined ? {} : { threadId: input.threadId }),
                ...(input?.afterSequence === undefined
                  ? {}
                  : { afterSequence: input.afterSequence }),
                cause,
              }),
          ),
        ),
      latestSequence: (input) =>
        eventStore.latestSequence(input).pipe(
          Effect.mapError(
            (cause) =>
              new EventSinkStreamError({
                ...(input?.threadId === undefined ? {} : { threadId: input.threadId }),
                cause,
              }),
          ),
        ),
      readByCommandId: (input) =>
        eventStore.readByCommandId(input).pipe(
          Stream.mapError(
            (cause) =>
              new EventSinkStreamError({
                cause,
              }),
          ),
        ),
    } satisfies EventSinkV2Shape);
  }),
);

/** Share the worker's outbox instance: enqueue wakeups are in-memory. */
export const layerFromStores = layerBase.pipe(Layer.provide(ScheduledTaskRuns.layer));

export const layer: Layer.Layer<
  EventSinkV2,
  never,
  EventStore.EventStoreV2 | ProjectionStore.ProjectionStoreV2 | SqlClient.SqlClient
> = layerFromStores.pipe(
  Layer.provide(
    Layer.mergeAll(
      CommandReceiptStore.layer,
      EffectOutbox.layer,
      ProjectStore.layer,
      TurnItemPositionStore.layer,
    ),
  ),
);
