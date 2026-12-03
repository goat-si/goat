import { CommandId, MessageId, ProviderTurnId, RunId, ThreadId } from "@goat/contracts";
import { MAX_RECOVERY_RESENDS } from "./goat/RecoveryResendLimits.ts";
// @effect-diagnostics nodeBuiltinImport:off
import * as NodeOS from "node:os";
import * as Context from "effect/Context";
import * as NodeSqliteClient from "@goat/shared/nodeSqliteClient";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schedule from "effect/Schedule";
import * as Schema from "effect/Schema";
import * as Semaphore from "effect/Semaphore";
import * as SqlClient from "effect/sql/SqlClient";
import {
  PROCESS_BOUND_EFFECT_TYPES,
  REPLAY_SAFE_EFFECT_TYPES_AFTER_PROCESS_LOSS,
} from "./EffectOutboxEffectTypes.ts";
export {
  PROCESS_BOUND_EFFECT_TYPES,
  REPLAY_SAFE_EFFECT_TYPES_AFTER_PROCESS_LOSS,
} from "./EffectOutboxEffectTypes.ts";
import type { EffectRow } from "./effectOutboxRow.ts";
import * as EffectExecutionFences from "./EffectExecutionFences.ts";
import { effectTypesForLane } from "./EffectExecutionPolicy.ts";
import type {
  OrchestrationEffectV2,
  PendingOrchestrationEffectV2,
  StartGuardSnapshot,
} from "./EffectOutboxEffectTypes.ts";
export type {
  OrchestrationEffectV2,
  PendingOrchestrationEffectV2,
} from "./EffectOutboxEffectTypes.ts";
import { forkParked } from "../serverActivation.ts";
import * as AutomationHold from "../automationHold.ts";
import * as HostPressureMonitor from "../fleet/pressure/HostPressureMonitor.ts";
import {
  OrchestrationEffectRequestV2,
  OrchestrationEffectStatusV2,
} from "./EffectOutboxRequest.ts";
export {
  OrchestrationEffectRequestV2,
  OrchestrationEffectStatusV2,
} from "./EffectOutboxRequest.ts";

/** Receipts deduplicate retries, and restart re-enqueues need far less than a week. Retain failed rows to keep deleted-thread worktrees. */
export const SETTLED_EFFECT_RETENTION = Duration.days(7);
const PRUNE_BATCH_SIZE = 500;

export class EffectOutboxError extends Schema.TaggedError<EffectOutboxError>()(
  "EffectOutboxError",
  {
    operation: Schema.String,
    effectId: Schema.optional(Schema.String),
    cause: Schema.optional(Schema.Defect()),
  },
) {
  override get message(): string {
    return `Orchestration effect outbox ${this.operation} failed${this.effectId === undefined ? "" : ` for ${this.effectId}`}.`;
  }
}

const isEffectOutboxError = Schema.is(EffectOutboxError);

export interface EffectOutboxV2Shape {
  readonly getExecution: () => Effect.Effect<
    EffectExecutionFences.EffectExecutionFences["Service"]
  >;
  readonly captureHeldBacklog: Effect.Effect<void, EffectOutboxError>;
  readonly awaitAvailable: Effect.Effect<void>;
  readonly awaitControlAvailable: Effect.Effect<void>;
  readonly awaitCleanupAvailable: Effect.Effect<void>;
  readonly awaitStartAvailable: Effect.Effect<void>;
  readonly notifyAvailable: (count?: number) => Effect.Effect<void>;
  readonly setStartGuard: (guard: Effect.Effect<StartGuardSnapshot>) => Effect.Effect<void>;
  readonly getStartGuard: Effect.Effect<StartGuardSnapshot>;
  /** Persist rows only. Notify workers after the surrounding transaction commits. */
  readonly enqueue: (
    effects: ReadonlyArray<PendingOrchestrationEffectV2>,
  ) => Effect.Effect<void, EffectOutboxError>;
  readonly get: (
    effectId: string,
  ) => Effect.Effect<Option.Option<OrchestrationEffectV2>, EffectOutboxError>;
  readonly listByCommandId: (
    commandId: CommandId,
  ) => Effect.Effect<ReadonlyArray<OrchestrationEffectV2>, EffectOutboxError>;
  readonly firstSteer: (
    threadId: ThreadId,
    messageId: MessageId,
  ) => Effect.Effect<Option.Option<OrchestrationEffectV2>, EffectOutboxError>;
  readonly hasDelegatedStop: (
    parentThreadId: ThreadId,
    childThreadId: ThreadId,
    childRunId: RunId,
  ) => Effect.Effect<boolean, EffectOutboxError>;
  readonly listNeverAttemptedStarts: (
    threadId: ThreadId,
  ) => Effect.Effect<ReadonlyArray<OrchestrationEffectV2>, EffectOutboxError>;
  readonly findOriginalStart: (
    threadId: ThreadId,
    runId: RunId,
  ) => Effect.Effect<
    Option.Option<{ readonly commandId: CommandId; readonly resendCount: number }>,
    EffectOutboxError
  >;
  readonly continuationSourceRunIds: (
    threadId: ThreadId,
  ) => Effect.Effect<ReadonlyArray<RunId>, EffectOutboxError>;
  readonly hasUnsettledInterrupt: (
    threadId: ThreadId,
    providerTurnIds: ReadonlyArray<ProviderTurnId>,
  ) => Effect.Effect<boolean, EffectOutboxError>;
  readonly cancelContinuations: (
    threadId: ThreadId,
    sourceRunIds: ReadonlyArray<RunId>,
  ) => Effect.Effect<ReadonlyArray<string>, EffectOutboxError>;
  readonly requeueSurvivorContinuation: (
    threadId: ThreadId,
    sourceRunId: RunId,
  ) => Effect.Effect<boolean, EffectOutboxError>;
  readonly requeueSurvivorStarts: (
    threadId: ThreadId,
    runIds: ReadonlyArray<RunId>,
  ) => Effect.Effect<void, EffectOutboxError>;
  readonly cancelUnsettled: (input: {
    readonly threadId: ThreadId;
    readonly effectTypes: ReadonlyArray<OrchestrationEffectRequestV2["type"]>;
    readonly reason: string;
    readonly preserveNeverAttemptedStarts?: boolean;
    readonly preserveStartRunIds?: ReadonlyArray<RunId>;
  }) => Effect.Effect<ReadonlyArray<string>, EffectOutboxError>;
  readonly signalCancellations: (effectIds: ReadonlyArray<string>) => Effect.Effect<void>;
  readonly awaitCancellation: (effectId: string) => Effect.Effect<void>;
  readonly clearCancellation: (effectId: string) => Effect.Effect<void>;
  /** Resolves once the effect is neither pending nor running, or right away when it does not exist. */
  readonly awaitSettled: (effectId: string) => Effect.Effect<void, EffectOutboxError>;
  readonly reconcileAfterProcessLossExcept: (
    threadIds: ReadonlyArray<ThreadId>,
    replayExcept?: ReadonlyArray<ThreadId>,
  ) => Effect.Effect<{ readonly requeued: number; readonly cancelled: number }, EffectOutboxError>;
  readonly reconcileAfterProcessLoss: Effect.Effect<
    { readonly requeued: number; readonly cancelled: number },
    EffectOutboxError
  >;
  readonly claimNext: (input: {
    readonly workerId: string;
    readonly leaseDurationMs: number;
    readonly excludeRestartContinuations?: boolean;
    readonly effectTypes?: ReadonlyArray<OrchestrationEffectRequestV2["type"]>;
  }) => Effect.Effect<Option.Option<OrchestrationEffectV2>, EffectOutboxError>;
  readonly nextClaimableAtFor: (
    effectTypes?: ReadonlyArray<OrchestrationEffectRequestV2["type"]>,
  ) => Effect.Effect<Option.Option<DateTime.Utc>, EffectOutboxError>;
  readonly nextClaimableAt: Effect.Effect<Option.Option<DateTime.Utc>, EffectOutboxError>;
  readonly succeed: (input: {
    readonly effectId: string;
    readonly workerId: string;
  }) => Effect.Effect<boolean, EffectOutboxError>;
  readonly retry: (input: {
    readonly effectId: string;
    readonly workerId: string;
    readonly error: string;
    readonly delayMs: number;
    /** Undo this claim's attempt when execution was deferred before doing work. */
    readonly undoAttempt?: boolean;
  }) => Effect.Effect<boolean, EffectOutboxError>;
  readonly fail: (input: {
    readonly effectId: string;
    readonly workerId: string;
    readonly error: string;
  }) => Effect.Effect<boolean, EffectOutboxError>;
  readonly pruneSettled: Effect.Effect<number, EffectOutboxError>;
}

export class EffectOutboxV2 extends Context.Service<EffectOutboxV2, EffectOutboxV2Shape>()(
  "goat/orchestration-v2/EffectOutbox/EffectOutboxV2",
) {}

const encodeRequest = Schema.encodeSync(Schema.fromJsonString(OrchestrationEffectRequestV2));
const encodeIds = Schema.encodeSync(Schema.fromJsonString(Schema.Array(Schema.String)));
const decodeRequest = Schema.decodeUnknownEffect(
  Schema.fromJsonString(OrchestrationEffectRequestV2),
);

const rowToEffect = (row: EffectRow) =>
  decodeRequest(row.payload_json).pipe(
    Effect.map((request): OrchestrationEffectV2 => ({
      id: row.effect_id,
      commandId: CommandId.make(row.command_id),
      threadId: ThreadId.make(row.thread_id),
      request,
      status: row.status as OrchestrationEffectStatusV2,
      attemptCount: row.attempt_count,
      availableAt: row.available_at,
      leaseOwner: row.lease_owner,
      leaseExpiresAt: row.lease_expires_at,
      createdAt: row.created_at,
      updatedAt: row.updated_at,
      completedAt: row.completed_at,
      lastError: row.last_error,
    })),
  );

export const layer = Layer.effect(
  EffectOutboxV2,
  Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    const fences = yield* EffectExecutionFences.EffectExecutionFences;
    const claimLock = yield* Semaphore.make(1);
    const pressure = yield* Effect.serviceOption(HostPressureMonitor.HostPressureMonitor);
    const startSlots = Math.max(2, Math.floor(NodeOS.availableParallelism() / 2));
    const sampleStartCapacity = Option.isSome(pressure)
      ? pressure.value.held.pipe(
          Effect.map((sample) => (sample?.level === "critical" ? 1 : startSlots)),
        )
      : Effect.succeed(startSlots);
    const hold = yield* AutomationHold.AutomationHold;
    let backlog: { readonly effects: string; readonly threads: string } | undefined;
    const heldBacklog = Effect.gen(function* () {
      return (yield* hold.current) === null ? undefined : backlog;
    });
    const backlogFilter = (held: typeof backlog) =>
      held === undefined
        ? sql``
        : sql`AND candidate.effect_id NOT IN (SELECT value FROM json_each(${held.effects}))
              AND candidate.thread_id NOT IN (SELECT value FROM json_each(${held.threads}))`;
    let startGuard: Effect.Effect<StartGuardSnapshot> = Effect.succeed({
      blockedThreads: [],
      survivors: [],
    });
    const available = yield* Queue.dropping<void>(64);
    const controlAvailable = yield* Queue.dropping<void>(1);
    const cleanupAvailable = yield* Queue.dropping<void>(1);
    const startAvailable = yield* Queue.dropping<void>(64);
    const cancellationSignals = new Map<string, Deferred.Deferred<void>>();
    const settledSignals = new Map<string, Deferred.Deferred<void>>();
    const signalSettled = (effectIds: ReadonlyArray<string>) =>
      Effect.forEach(
        effectIds,
        (effectId) => {
          const signal = settledSignals.get(effectId);
          if (signal === undefined) return Effect.void;
          settledSignals.delete(effectId);
          return Deferred.succeed(signal, undefined);
        },
        { discard: true },
      );
    const notifyAvailable = (count = 1) =>
      Queue.offerAll(
        available,
        Array.from({ length: Math.min(64, Math.max(0, Math.floor(count))) }, () => undefined),
      ).pipe(
        Effect.andThen(
          Queue.offerAll(
            startAvailable,
            Array.from({ length: Math.min(64, Math.max(0, Math.floor(count))) }, () => undefined),
          ),
        ),
        Effect.andThen(Queue.offer(controlAvailable, undefined)),
        Effect.andThen(Queue.offer(cleanupAvailable, undefined)),
        Effect.asVoid,
      );
    // Retry backoff must block later effects so turns cannot race a pending rollback.
    const claimableCandidatePredicate = (
      occupancy: Effect.Success<
        ReturnType<EffectExecutionFences.EffectExecutionFences["Service"]["snapshotWith"]>
      >,
      availableBefore?: string,
      excludeRestartContinuations = false,
      effectTypes?: ReadonlyArray<OrchestrationEffectRequestV2["type"]>,
      guard: StartGuardSnapshot = { blockedThreads: [], survivors: [] },
    ) => {
      const allowedSurvivor = sql`EXISTS (SELECT 1 FROM orchestration_v2_projection_runs AS survivor_run, json_each(${JSON.stringify(guard.survivors)}) AS survivor WHERE survivor_run.thread_id = candidate.thread_id AND json_valid(candidate.payload_json) AND survivor_run.run_id = json_extract(candidate.payload_json, '$.runId') AND json_valid(survivor_run.payload_json) AND json_extract(survivor_run.payload_json, '$.restartContinuationOfRunId') = json_extract(survivor.value, '$.sourceRunId') AND candidate.thread_id = json_extract(survivor.value, '$.threadId'))`;
      return sql`
        ${
          availableBefore === undefined
            ? sql`1 = 1`
            : sql`candidate.available_at <= ${availableBefore}`
        }
        AND candidate.status = 'pending'
        AND (candidate.effect_type != 'provider-turn.start' OR candidate.thread_id NOT IN (SELECT value FROM json_each(${encodeIds(guard.blockedThreads)})) OR ${allowedSurvivor})
        AND ${effectTypes === undefined ? sql`1 = 1` : effectTypes.length === 0 ? sql`0 = 1` : sql`candidate.effect_type IN ${sql.in(effectTypes)}`}
        AND ${occupancy.titleAtCapacity ? sql`candidate.effect_type != 'thread-title.generate'` : sql`1 = 1`}
        AND ${occupancy.titleThreads.length === 0 ? sql`1 = 1` : sql`(candidate.effect_type != 'thread-title.generate' OR candidate.thread_id NOT IN ${sql.in(occupancy.titleThreads)})`}
        AND ${occupancy.mainThreads.length === 0 ? sql`1 = 1` : sql`(candidate.effect_type = 'thread-title.generate' OR candidate.thread_id NOT IN ${sql.in(occupancy.mainThreads)})`}
        AND ${occupancy.fullLanes.length === 0 ? sql`1 = 1` : sql`candidate.effect_type NOT IN ${sql.in(occupancy.fullLanes.flatMap(effectTypesForLane))}`}
        AND NOT EXISTS (
          SELECT 1
          FROM orchestration_v2_effect_outbox AS active
          WHERE active.thread_id = candidate.thread_id
            AND (
              active.status = 'running'
              OR (
                active.status = 'pending'
                AND active.rowid < candidate.rowid
                AND ${
                  excludeRestartContinuations
                    ? sql`active.effect_type != 'provider-runtime.continue'`
                    : sql`1 = 1`
                }
              )
            )
            AND NOT ((candidate.effect_type = 'provider-runtime.continue' OR (candidate.effect_type = 'provider-turn.start' AND ${allowedSurvivor})) AND active.effect_type = 'provider-turn.start' AND active.status = 'pending' AND active.thread_id IN (SELECT value FROM json_each(${encodeIds(guard.blockedThreads)})))
            AND (
              (
                candidate.effect_type = 'thread-title.generate'
                AND active.effect_type = 'thread-title.generate'
              )
              OR
              (
                candidate.effect_type != 'thread-title.generate'
                AND active.effect_type != 'thread-title.generate'
              )
            )
        )
      `;
    };

    const cancellationSignal = (effectId: string) => {
      const existing = cancellationSignals.get(effectId);
      if (existing !== undefined) return existing;
      const created = Deferred.makeUnsafe<void>();
      cancellationSignals.set(effectId, created);
      return created;
    };

    const decodeRows = (operation: string, rows: ReadonlyArray<EffectRow>) =>
      Effect.forEach(rows, rowToEffect).pipe(
        Effect.mapError((cause) => new EffectOutboxError({ operation, cause })),
      );

    const retireAdmissions = Effect.fn("EffectOutbox.retireAdmissions")(
      (admissions: ReadonlyArray<OrchestrationEffectV2>, effectIds: ReadonlyArray<string>) =>
        Effect.forEach(
          admissions.filter((claim) => effectIds.includes(claim.id)),
          (claim) => fences.retireAdmission(claim),
          { discard: true },
        ),
    );

    const reconcileAfterProcessLossExcept = Effect.fn(
      "EffectOutbox.reconcileAfterProcessLossExcept",
    )(
      function* (
        threadIds: ReadonlyArray<ThreadId>,
        replayExcept: ReadonlyArray<ThreadId> = threadIds,
      ) {
        const admissions = yield* fences.admissions;
        const now = DateTime.formatIso(yield* DateTime.now);
        const cancelledRows = yield* sql<{ readonly effect_id: string }>`
          UPDATE orchestration_v2_effect_outbox
          SET
            status = 'cancelled',
            lease_owner = NULL,
            lease_expires_at = NULL,
            completed_at = ${now},
            updated_at = ${now},
            last_error = 'Cancelled because the server process ended before the effect completed.'
          WHERE status IN ('pending', 'running')
            AND thread_id NOT IN (SELECT value FROM json_each(${encodeIds(threadIds)}))
            AND effect_type IN ${sql.in(PROCESS_BOUND_EFFECT_TYPES)}
            AND NOT (effect_type = 'provider-turn.start' AND status = 'pending' AND attempt_count = 0)
          RETURNING effect_id
        `;
        const requeuedRows = yield* sql<{ readonly effect_id: string }>`
          UPDATE orchestration_v2_effect_outbox
          SET
            status = 'pending',
            lease_owner = NULL,
            lease_expires_at = NULL,
            available_at = ${now},
            updated_at = ${now},
            last_error = 'Requeued after the previous server process ended.'
          WHERE status = 'running'
            AND thread_id NOT IN (SELECT value FROM json_each(${encodeIds(replayExcept)}))
            AND effect_type IN ${sql.in(REPLAY_SAFE_EFFECT_TYPES_AFTER_PROCESS_LOSS)}
          RETURNING effect_id
        `;
        yield* retireAdmissions(
          admissions,
          [...cancelledRows, ...requeuedRows].map((row) => row.effect_id),
        );
        if (requeuedRows.length > 0) yield* notifyAvailable(requeuedRows.length);
        return { requeued: requeuedRows.length, cancelled: cancelledRows.length };
      },
      Effect.mapError(
        (cause) => new EffectOutboxError({ operation: "reconcile-process-loss", cause }),
      ),
    );

    const service: EffectOutboxV2Shape = {
      getExecution: () => Effect.succeed(fences),
      captureHeldBacklog: Effect.gen(function* () {
        if (backlog !== undefined) return;
        // Re-snapshot on each process start while held: new work from a previous held
        // process joins the backlog conservatively. Freeze whole threads so a copied
        // rollback cannot be overtaken by a new turn on the same thread.
        const rows = yield* sql<{ readonly effect_id: string; readonly thread_id: string }>`
          SELECT effect_id, thread_id FROM orchestration_v2_effect_outbox
          WHERE status IN ('pending', 'running')
        `.pipe(NodeSqliteClient.readOnly);
        backlog = {
          effects: encodeIds(rows.map((row) => row.effect_id)),
          threads: encodeIds([...new Set(rows.map((row) => row.thread_id))]),
        };
      }).pipe(
        Effect.mapError(
          (cause) => new EffectOutboxError({ operation: "capture-held-backlog", cause }),
        ),
      ),
      enqueue: Effect.fn("EffectOutbox.enqueue")(
        function* (effects) {
          const now = yield* DateTime.now;
          const nowIso = DateTime.formatIso(now);
          yield* Effect.forEach(
            effects,
            (effect) => sql`
              INSERT INTO orchestration_v2_effect_outbox (
                effect_id,
                command_id,
                thread_id,
                effect_type,
                payload_json,
                status,
                attempt_count,
                available_at,
                created_at,
                updated_at
              )
              VALUES (
                ${effect.id},
                ${effect.commandId},
                ${effect.threadId},
                ${effect.request.type},
                ${encodeRequest(effect.request)},
                'pending',
                0,
                ${DateTime.formatIso(effect.availableAt ?? now)},
                ${nowIso},
                ${nowIso}
              )
              ON CONFLICT(effect_id) DO NOTHING
            `,
            { concurrency: 1, discard: true },
          );
          // EventSink owns the corresponding post-commit notification.
        },
        Effect.mapError((cause) => new EffectOutboxError({ operation: "enqueue", cause })),
      ),
      get: (effectId) =>
        sql<EffectRow>`
          SELECT *
          FROM orchestration_v2_effect_outbox
          WHERE effect_id = ${effectId}
          LIMIT 1
        `.pipe(
          NodeSqliteClient.readOnly,
          Effect.flatMap((rows) => {
            const row = rows[0];
            return row === undefined ? Effect.succeedNone : rowToEffect(row).pipe(Effect.asSome);
          }),
          Effect.mapError((cause) => new EffectOutboxError({ operation: "get", effectId, cause })),
        ),
      awaitAvailable: Queue.take(available),
      awaitControlAvailable: Queue.take(controlAvailable),
      awaitCleanupAvailable: Queue.take(cleanupAvailable),
      awaitStartAvailable: Queue.take(startAvailable),
      notifyAvailable,
      getStartGuard: Effect.suspend(() => startGuard),
      setStartGuard: (guard) =>
        Effect.sync(() => {
          startGuard = guard;
        }),
      listByCommandId: (commandId) =>
        sql<EffectRow>`
          SELECT *
          FROM orchestration_v2_effect_outbox
          WHERE command_id = ${commandId}
          ORDER BY created_at ASC, effect_id ASC
        `.pipe(
          NodeSqliteClient.readOnly,
          Effect.flatMap((rows) => decodeRows("list", rows)),
          Effect.mapError((cause) =>
            isEffectOutboxError(cause)
              ? cause
              : new EffectOutboxError({ operation: "list", cause }),
          ),
        ),
      firstSteer: (threadId, messageId) =>
        sql<EffectRow>`SELECT * FROM orchestration_v2_effect_outbox WHERE thread_id = ${threadId} AND effect_type = 'provider-turn.steer' AND json_extract(payload_json, '$.messageId') = ${messageId} ORDER BY rowid ASC LIMIT 1`.pipe(
          NodeSqliteClient.readOnly,
          Effect.flatMap((rows) => decodeRows("first-steer", rows)),
          Effect.map((effects) => Option.fromNullishOr(effects[0])),
          Effect.mapError((cause) =>
            isEffectOutboxError(cause)
              ? cause
              : new EffectOutboxError({ operation: "first-steer", cause }),
          ),
        ),
      listNeverAttemptedStarts: (threadId) =>
        sql<EffectRow>`SELECT * FROM orchestration_v2_effect_outbox
          WHERE thread_id = ${threadId} AND effect_type = 'provider-turn.start'
            AND status = 'pending' AND attempt_count = 0`.pipe(
          NodeSqliteClient.readOnly,
          Effect.flatMap((rows) => decodeRows("list", rows)),
          Effect.mapError((cause) =>
            isEffectOutboxError(cause)
              ? cause
              : new EffectOutboxError({ operation: "list", cause }),
          ),
        ),
      hasDelegatedStop: (parentThreadId, childThreadId, childRunId) =>
        sql<{ readonly found: number }>`SELECT 1 AS found
          FROM orchestration_v2_effect_outbox AS stop INDEXED BY orchestration_v2_effect_outbox_thread_status_idx
          WHERE stop.thread_id = ${parentThreadId}
            AND stop.status IN ('pending', 'running', 'succeeded', 'failed', 'cancelled')
            AND stop.effect_type = 'delegated-tasks.stop'
            AND stop.rowid > COALESCE((SELECT original.rowid FROM orchestration_v2_effect_outbox AS original INDEXED BY orchestration_v2_effect_outbox_thread_status_idx
              WHERE original.thread_id = ${childThreadId}
                AND original.status IN ('pending', 'running', 'succeeded', 'failed', 'cancelled')
                AND original.effect_type = 'provider-turn.start'
                AND CASE WHEN json_valid(original.payload_json) THEN json_extract(original.payload_json, '$.runId') = ${childRunId} ELSE 0 END
              ORDER BY original.rowid ASC LIMIT 1), -1)
            AND CASE WHEN json_valid(stop.payload_json) THEN
              json_type(stop.payload_json, '$.childThreadIds') IS NULL OR EXISTS (
                SELECT 1 FROM json_each(stop.payload_json, '$.childThreadIds') WHERE value = ${childThreadId}
              ) ELSE 0 END
          LIMIT 1`.pipe(
          NodeSqliteClient.readOnly,
          Effect.map((rows) => rows.length > 0),
          Effect.mapError(
            (cause) => new EffectOutboxError({ operation: "has-delegated-stop", cause }),
          ),
        ),
      findOriginalStart: (threadId, runId) => {
        const prefix = `effect:recovery-resend:${runId}:`;
        return sql<{ readonly command_id: string; readonly resend_count: number }>`
          SELECT original.command_id, (SELECT COUNT(*) FROM (
            SELECT effect_id FROM orchestration_v2_effect_outbox
            WHERE thread_id = ${threadId} AND substr(effect_id, 1, length(${prefix})) = ${prefix}
            LIMIT ${MAX_RECOVERY_RESENDS}
          )) AS resend_count
          FROM orchestration_v2_effect_outbox AS original
          WHERE original.thread_id = ${threadId} AND original.effect_type = 'provider-turn.start'
            AND CASE WHEN json_valid(original.payload_json) THEN json_extract(original.payload_json, '$.runId') = ${runId} ELSE 0 END
          ORDER BY original.rowid ASC LIMIT 1
        `.pipe(
          NodeSqliteClient.readOnly,
          Effect.map((rows) =>
            rows[0] === undefined
              ? Option.none()
              : Option.some({
                  commandId: CommandId.make(rows[0].command_id),
                  resendCount: rows[0].resend_count,
                }),
          ),
          Effect.mapError(
            (cause) => new EffectOutboxError({ operation: "find-original-start", cause }),
          ),
        );
      },
      hasUnsettledInterrupt: Effect.fn("EffectOutbox.hasUnsettledInterrupt")(
        function* (threadId, providerTurnIds) {
          if (providerTurnIds.length === 0) return false;
          const rows = yield* sql<{ readonly found: number }>`
            SELECT 1 AS found FROM orchestration_v2_effect_outbox
            WHERE thread_id = ${threadId}
              AND effect_type = 'provider-turn.interrupt'
              AND status IN ('pending', 'running')
              AND CASE WHEN json_valid(payload_json)
                THEN json_extract(payload_json, '$.providerTurnId') IN
                  (SELECT value FROM json_each(${encodeIds(providerTurnIds)}))
                ELSE 1 END
            LIMIT 1
          `.pipe(NodeSqliteClient.readOnly);
          return rows.length > 0;
        },
        Effect.mapError((cause) => new EffectOutboxError({ operation: "list", cause })),
      ),
      continuationSourceRunIds: Effect.fn("EffectOutbox.continuationSourceRunIds")(
        function* (threadId) {
          const rows = yield* sql<{ readonly source: string }>`
          SELECT json_extract(payload_json, '$.sourceRunId') AS source
          FROM orchestration_v2_effect_outbox
          WHERE thread_id = ${threadId} AND effect_type = 'provider-runtime.continue'
            AND status IN ('pending', 'running', 'succeeded')
            AND CASE WHEN json_valid(payload_json) THEN json_type(payload_json, '$.sourceRunId') = 'text' AND effect_id = 'effect:restart-continuation:' || json_extract(payload_json, '$.sourceRunId') ELSE 0 END
          LIMIT 257
        `;
          if (rows.length > 256)
            return yield* new EffectOutboxError({
              operation: "list",
              cause: "Too many restart continuations to recover safely.",
            });
          return rows.map((row) => RunId.make(row.source));
        },
        Effect.mapError((cause) => new EffectOutboxError({ operation: "list", cause })),
      ),
      cancelContinuations: Effect.fn("EffectOutbox.cancelContinuations")(
        function* (threadId, sourceRunIds) {
          if (sourceRunIds.length === 0) return [];
          const ids = sourceRunIds.map((runId) => `effect:restart-continuation:${runId}`);
          const now = DateTime.formatIso(yield* DateTime.now);
          const rows = yield* sql<{ readonly effect_id: string }>`
          UPDATE orchestration_v2_effect_outbox
          SET status = 'cancelled', lease_owner = NULL, lease_expires_at = NULL,
            completed_at = ${now}, updated_at = ${now}, last_error = 'The surviving Codex turn already settled.'
          WHERE thread_id = ${threadId} AND effect_type = 'provider-runtime.continue'
            AND status IN ('pending', 'running') AND effect_id IN ${sql.in(ids)}
          RETURNING effect_id
        `;
          return rows.map((row) => row.effect_id);
        },
        Effect.mapError((cause) => new EffectOutboxError({ operation: "cancel-unsettled", cause })),
      ),
      requeueSurvivorContinuation: Effect.fn("EffectOutbox.requeueSurvivorContinuation")(
        function* (threadId, sourceRunId) {
          const now = DateTime.formatIso(yield* DateTime.now);
          const rows = yield* sql<{ readonly effect_id: string }>`
            UPDATE orchestration_v2_effect_outbox
            SET status = 'pending', attempt_count = 0, available_at = ${now},
              lease_owner = NULL, lease_expires_at = NULL, completed_at = NULL,
              updated_at = ${now}, last_error = NULL
            WHERE thread_id = ${threadId}
              AND effect_id = ${`effect:restart-continuation:${sourceRunId}`}
              AND effect_type = 'provider-runtime.continue'
              AND CASE WHEN json_valid(payload_json)
                THEN json_extract(payload_json, '$.sourceRunId') = ${sourceRunId}
                ELSE 0 END
            RETURNING effect_id
          `;
          if (rows.length > 0) yield* notifyAvailable(rows.length);
          return rows.length > 0;
        },
        Effect.mapError((cause) => new EffectOutboxError({ operation: "enqueue", cause })),
      ),
      requeueSurvivorStarts: Effect.fn("EffectOutbox.requeueSurvivorStarts")(
        function* (threadId, runIds) {
          if (runIds.length === 0) return;
          const now = DateTime.formatIso(yield* DateTime.now);
          const rows = yield* sql<{ readonly effect_id: string }>`
          UPDATE orchestration_v2_effect_outbox SET status = 'pending', lease_owner = NULL,
            lease_expires_at = NULL, available_at = ${now}, updated_at = ${now}
          WHERE thread_id = ${threadId} AND effect_type = 'provider-turn.start' AND status = 'running'
            AND CASE WHEN json_valid(payload_json) THEN json_extract(payload_json, '$.runId') IN (SELECT value FROM json_each(${encodeIds(runIds)})) ELSE 0 END
          RETURNING effect_id
        `;
          if (rows.length > 0) yield* notifyAvailable(rows.length);
        },
        Effect.mapError(
          (cause) => new EffectOutboxError({ operation: "reconcile-process-loss", cause }),
        ),
      ),
      cancelUnsettled: Effect.fn("EffectOutbox.cancelUnsettled")(
        function* ({
          threadId,
          effectTypes,
          reason,
          preserveStartRunIds = [],
          preserveNeverAttemptedStarts = false,
        }) {
          if (effectTypes.length === 0) return [];
          const now = DateTime.formatIso(yield* DateTime.now);
          const rows = yield* sql<{ readonly effect_id: string }>`
            UPDATE orchestration_v2_effect_outbox
            SET
              status = 'cancelled',
              lease_owner = NULL,
              lease_expires_at = NULL,
              completed_at = ${now},
              updated_at = ${now},
              last_error = ${reason}
            WHERE thread_id = ${threadId}
              AND status IN ('pending', 'running')
              AND effect_type IN ${sql.in(effectTypes)}
              AND ${preserveNeverAttemptedStarts ? sql`NOT (effect_type = 'provider-turn.start' AND status = 'pending' AND attempt_count = 0)` : sql`1 = 1`}
              AND CASE WHEN effect_type = 'provider-turn.start' AND json_array_length(${encodeIds(preserveStartRunIds)}) > 0 THEN
                CASE WHEN json_valid(payload_json) THEN COALESCE(json_extract(payload_json, '$.runId') NOT IN (SELECT value FROM json_each(${encodeIds(preserveStartRunIds)})), 0) ELSE 0 END
                ELSE 1 END
            RETURNING effect_id
          `;
          return rows.map(({ effect_id }) => effect_id);
        },
        Effect.mapError((cause) => new EffectOutboxError({ operation: "cancel-unsettled", cause })),
      ),
      signalCancellations: Effect.fn("EffectOutbox.signalCancellations")(function* (effectIds) {
        // EventSink calls this only after its cancellation transaction commits.
        yield* retireAdmissions(yield* fences.admissions, effectIds);
        yield* Effect.forEach(
          effectIds,
          (effectId) => {
            const signal = cancellationSignals.get(effectId);
            return signal === undefined ? Effect.void : Deferred.succeed(signal, undefined);
          },
          { discard: true },
        );
        yield* signalSettled(effectIds);
        if (effectIds.length > 0) yield* notifyAvailable(effectIds.length);
      }),
      awaitCancellation: (effectId) => Deferred.await(cancellationSignal(effectId)),
      clearCancellation: (effectId) =>
        Effect.sync(() => {
          cancellationSignals.delete(effectId);
        }),
      awaitSettled: Effect.fn("EffectOutbox.awaitSettled")(function* (effectId) {
        // Registered before the read, so a settle right after it still resolves.
        const signal = settledSignals.get(effectId) ?? Deferred.makeUnsafe<void>();
        settledSignals.set(effectId, signal);
        const effect = yield* service.get(effectId);
        if (Option.exists(effect, ({ status }) => status === "pending" || status === "running")) {
          return yield* Deferred.await(signal);
        }
        yield* signalSettled([effectId]);
      }),
      reconcileAfterProcessLoss: reconcileAfterProcessLossExcept([]),
      reconcileAfterProcessLossExcept,
      // The worker polls for the next effect even when there is no work to claim.
      claimNext: Effect.fnUntraced(
        function* ({
          workerId,
          leaseDurationMs,
          excludeRestartContinuations = false,
          effectTypes,
        }) {
          const held = yield* heldBacklog;
          const startState = yield* startGuard;
          const startCapacity = yield* sampleStartCapacity;
          const occupancy = yield* fences.snapshotWith({ startCapacity, startSlots });
          const now = yield* DateTime.now;
          const nowIso = DateTime.formatIso(now);
          const leaseExpiresAt = DateTime.formatIso(
            DateTime.add(now, { milliseconds: Math.max(1, leaseDurationMs) }),
          );
          // Idle claims return empty; tracing their full SQL on every poll overwhelms useful traces.
          const claimStatement = sql<EffectRow>`
            UPDATE orchestration_v2_effect_outbox
            SET
              status = 'running',
              attempt_count = attempt_count + 1,
              lease_owner = ${workerId},
              lease_expires_at = ${leaseExpiresAt},
              updated_at = ${nowIso},
              last_error = NULL
            WHERE effect_id = (
              SELECT candidate.effect_id
              FROM orchestration_v2_effect_outbox AS candidate
              WHERE ${claimableCandidatePredicate(occupancy, nowIso, excludeRestartContinuations, effectTypes, startState)}${backlogFilter(held)}
                AND ${excludeRestartContinuations ? sql`candidate.effect_type != 'provider-runtime.continue'` : sql`1 = 1`}
              ORDER BY candidate.available_at ASC, candidate.created_at ASC, candidate.effect_id ASC
              LIMIT 1
            )
            RETURNING *
          `;
          const rows = yield* claimStatement.pipe(Effect.withTracerEnabled(false));
          const row = rows[0];
          if (row === undefined) return Option.none();
          const effect = yield* rowToEffect(row);
          yield* fences.admitClaim(effect);
          cancellationSignal(effect.id);
          return Option.some(effect);
        },
        claimLock.withPermit,
        Effect.uninterruptible,
        Effect.mapError((cause) => new EffectOutboxError({ operation: "claim", cause })),
      ),
      nextClaimableAtFor: Effect.fn("EffectOutbox.nextClaimableAtFor")(
        function* (effectTypes) {
          const held = yield* heldBacklog;
          const startState = yield* startGuard;
          const startCapacity = yield* sampleStartCapacity;
          const occupancy = yield* fences.snapshotWith({ startCapacity, startSlots });
          const rows = yield* sql<{ readonly available_at: string | null }>`
          SELECT MIN(candidate.available_at) AS available_at
          FROM orchestration_v2_effect_outbox AS candidate
          WHERE ${claimableCandidatePredicate(occupancy, undefined, false, effectTypes, startState)}${backlogFilter(held)}
        `.pipe(NodeSqliteClient.readOnly, Effect.withTracerEnabled(false));
          const availableAt = rows[0]?.available_at;
          if (availableAt === undefined || availableAt === null) return Option.none();
          const parsed = DateTime.make(availableAt);
          if (Option.isNone(parsed)) {
            return yield* new EffectOutboxError({
              operation: "next-claimable",
              cause: `Invalid available_at timestamp: ${availableAt}`,
            });
          }
          return parsed;
        },
        Effect.mapError((cause) =>
          isEffectOutboxError(cause)
            ? cause
            : new EffectOutboxError({ operation: "next-claimable", cause }),
        ),
      ),
      nextClaimableAt: Effect.suspend(() => service.nextClaimableAtFor()),
      succeed: Effect.fn("EffectOutbox.succeed")(
        function* ({ effectId, workerId }) {
          const admissions = yield* fences.admissions;
          const now = DateTime.formatIso(yield* DateTime.now);
          const rows = yield* sql<{ readonly effect_id: string }>`
            UPDATE orchestration_v2_effect_outbox
            SET
              status = 'succeeded',
              lease_owner = NULL,
              lease_expires_at = NULL,
              completed_at = ${now},
              updated_at = ${now},
              last_error = NULL
            WHERE effect_id = ${effectId}
              AND status = 'running'
              AND lease_owner = ${workerId}
            RETURNING effect_id
          `;
          if (rows.length === 1) {
            yield* retireAdmissions(admissions, [effectId]);
            cancellationSignals.delete(effectId);
            yield* signalSettled([effectId]);
            yield* notifyAvailable();
          }
          return rows.length === 1;
        },
        (effect, { effectId }) =>
          effect.pipe(
            Effect.mapError(
              (cause) => new EffectOutboxError({ operation: "succeed", effectId, cause }),
            ),
          ),
      ),
      retry: Effect.fn("EffectOutbox.retry")(
        function* ({ effectId, workerId, error, delayMs, undoAttempt = false }) {
          const admissions = yield* fences.admissions;
          const now = yield* DateTime.now;
          const nowIso = DateTime.formatIso(now);
          const availableAt = DateTime.formatIso(
            DateTime.add(now, { milliseconds: Math.max(0, delayMs) }),
          );
          const rows = yield* sql<{ readonly effect_id: string }>`
            UPDATE orchestration_v2_effect_outbox
            SET
              status = 'pending',
              attempt_count = attempt_count - ${undoAttempt ? 1 : 0},
              available_at = ${availableAt},
              lease_owner = NULL,
              lease_expires_at = NULL,
              updated_at = ${nowIso},
              last_error = ${error}
            WHERE effect_id = ${effectId}
              AND status = 'running'
              AND lease_owner = ${workerId}
            RETURNING effect_id
          `;
          if (rows.length === 1) {
            yield* retireAdmissions(admissions, [effectId]);
            cancellationSignals.delete(effectId);
            yield* notifyAvailable();
          }
          return rows.length === 1;
        },
        (effect, { effectId }) =>
          effect.pipe(
            Effect.mapError(
              (cause) => new EffectOutboxError({ operation: "retry", effectId, cause }),
            ),
          ),
      ),
      fail: Effect.fn("EffectOutbox.fail")(
        function* ({ effectId, workerId, error }) {
          const admissions = yield* fences.admissions;
          const now = DateTime.formatIso(yield* DateTime.now);
          const rows = yield* sql<{ readonly effect_id: string }>`
            UPDATE orchestration_v2_effect_outbox
            SET
              status = 'failed',
              lease_owner = NULL,
              lease_expires_at = NULL,
              completed_at = ${now},
              updated_at = ${now},
              last_error = ${error}
            WHERE effect_id = ${effectId}
              AND status = 'running'
              AND lease_owner = ${workerId}
            RETURNING effect_id
          `;
          if (rows.length === 1) {
            yield* retireAdmissions(admissions, [effectId]);
            cancellationSignals.delete(effectId);
            yield* signalSettled([effectId]);
            yield* notifyAvailable();
          }
          return rows.length === 1;
        },
        (effect, { effectId }) =>
          effect.pipe(
            Effect.mapError(
              (cause) => new EffectOutboxError({ operation: "fail", effectId, cause }),
            ),
          ),
      ),
      pruneSettled: Effect.gen(function* () {
        const cutoff = DateTime.formatIso(
          DateTime.subtractDuration(yield* DateTime.now, SETTLED_EFFECT_RETENTION),
        );
        // Separate batch statements release the write lock between batches.
        const deleteBatch = sql<{ readonly effect_id: string }>`
          DELETE FROM orchestration_v2_effect_outbox
          WHERE rowid IN (
            SELECT rowid
            FROM orchestration_v2_effect_outbox
            WHERE status IN ('succeeded', 'cancelled')
              AND completed_at < ${cutoff}
              AND NOT (effect_type = 'provider-runtime.continue' AND EXISTS (
                SELECT 1 FROM orchestration_v2_projection_runs AS recovery_run
                WHERE recovery_run.thread_id = orchestration_v2_effect_outbox.thread_id
                  AND recovery_run.status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
                  AND CASE WHEN json_valid(recovery_run.payload_json) AND json_valid(orchestration_v2_effect_outbox.payload_json)
                    THEN json_extract(recovery_run.payload_json, '$.restartContinuationOfRunId') = json_extract(orchestration_v2_effect_outbox.payload_json, '$.sourceRunId')
                    ELSE 0 END
              ))
              AND NOT (effect_type = 'provider-turn.start' AND EXISTS (
                SELECT 1 FROM orchestration_v2_projection_runs AS recovery_run
                WHERE recovery_run.thread_id = orchestration_v2_effect_outbox.thread_id
                  AND recovery_run.status IN ('queued', 'preparing', 'starting', 'running', 'waiting')
                  AND recovery_run.run_id = CASE WHEN json_valid(orchestration_v2_effect_outbox.payload_json)
                    THEN json_extract(orchestration_v2_effect_outbox.payload_json, '$.runId') ELSE NULL END
              ))
            LIMIT ${PRUNE_BATCH_SIZE}
          )
          RETURNING effect_id
        `;
        let pruned = 0;
        while (true) {
          const deleted = (yield* deleteBatch).length;
          pruned += deleted;
          if (deleted < PRUNE_BATCH_SIZE) return pruned;
          yield* Effect.yieldNow;
        }
      }).pipe(
        Effect.mapError((cause) => new EffectOutboxError({ operation: "prune-settled", cause })),
      ),
    };

    return service;
  }),
).pipe(Layer.provide(EffectExecutionFences.layer));

export const layerPruneWorker = Layer.effectDiscard(
  Effect.gen(function* () {
    const outbox = yield* EffectOutboxV2;
    yield* forkParked(
      outbox.pruneSettled.pipe(
        Effect.catch((cause) => Effect.logWarning("Failed to prune settled effects", { cause })),
        Effect.repeat(Schedule.spaced(Duration.hours(1))),
      ),
      { settleDelay: true },
    );
  }),
);
