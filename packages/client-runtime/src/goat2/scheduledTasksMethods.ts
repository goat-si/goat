import {
  CommandId,
  ProjectId,
  ProviderInstanceId,
  RunId,
  ScheduledTask,
  ScheduledTaskError,
  ScheduledTaskId,
  ScheduledTaskListResult,
  ScheduledTaskWebhookFilter,
  ScheduledTaskWebhookUrlUnavailableReason,
  ThreadId,
  WS_METHODS,
  type ScheduledTask as ScheduledTaskType,
  type ScheduledTaskDeleteInput,
  type ScheduledTaskDeleteResult,
  type ScheduledTaskListInput,
  type ScheduledTaskListResult as ScheduledTaskListResultType,
  type ScheduledTaskMutationResult,
  type ScheduledTaskRotateWebhookTokenInput,
  type ScheduledTaskRotateWebhookSecretResult,
  type ScheduledTaskRun,
  type ScheduledTaskRunNowInput,
  type ScheduledTaskRunNowResult,
  type ScheduledTaskSchedule as V1ScheduledTaskSchedule,
  type ScheduledTaskSetEnabledInput,
  type ScheduledTaskUpsertInput,
  type ScheduledTaskWebhookEndpoint,
  ScheduledTaskListAppEventCatalogResult,
  ScheduledTaskListAppEventAttemptsResult,
  ScheduledTaskTestAppEventResult,
  ScheduledTaskGetWebhookDeliveryInput,
  ScheduledTaskListWebhookDeliveriesInput,
  ScheduledTaskListWebhookDeliveriesResult,
  ScheduledTaskReplayWebhookDeliveryInput,
  ScheduledTaskTestWebhookInput,
  ScheduledTaskWebhookDelivery,
  ScheduledTaskWebhookDeliveryOutcome,
  ScheduledTaskWebhookDeliverySummary,
  ScheduledTaskWebhookQueuedDeliveryResult,
  type ScheduledTaskGetWebhookDeliveryResult,
  type ScheduledTaskListWebhookDeliveriesResult as ScheduledTaskListWebhookDeliveriesResultType,
  type ScheduledTaskWebhookQueuedDeliveryResult as ScheduledTaskWebhookQueuedDeliveryResultType,
} from "@goat2/contracts";
import type {
  ScheduledTaskLastRun,
  ScheduledTaskSchedule as Goat2ScheduledTaskSchedule,
  ScheduledTaskWebhookDelivery as Goat2ScheduledTaskWebhookDelivery,
  ScheduledTaskView,
} from "@goat2/contracts-rs";
import * as Cause from "effect/Cause";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import {
  Goat2CommandError,
  Goat2ResultUnknownError,
  Goat2WireClosedError,
  Goat2WireError,
  type makeGoat2Wire,
} from "./wire.ts";

type Wire = Effect.Success<ReturnType<typeof makeGoat2Wire>>;
type ScheduledTasksListener = (result: ScheduledTaskListResultType) => void;

export const DEFAULT_SCHEDULED_TASKS_POLL_INTERVAL_MS = 15_000;

export interface Goat2ScheduledTasksSubscribeOptions {
  readonly pollIntervalMs?: number;
}

const FALLBACK_ISO = "1970-01-01T00:00:00.000Z";
const DEFAULT_MODEL_INSTANCE = ProviderInstanceId.make("codex");

function snapshotSignature(tasks: ReadonlyArray<ScheduledTaskType>): string {
  return JSON.stringify(tasks);
}

const decodeScheduledTask = Schema.decodeUnknownSync(ScheduledTask);
const decodeScheduledTaskList = Schema.decodeUnknownSync(ScheduledTaskListResult);
const decodeWebhookFilterOption = Schema.decodeUnknownOption(ScheduledTaskWebhookFilter);
const decodeWebhookUnavailableReasonOption = Schema.decodeUnknownOption(
  ScheduledTaskWebhookUrlUnavailableReason,
);
const decodeWebhookDeliverySummary = Schema.decodeUnknownSync(ScheduledTaskWebhookDeliverySummary);
const decodeWebhookDelivery = Schema.decodeUnknownSync(ScheduledTaskWebhookDelivery);
const decodeWebhookDeliveryList = Schema.decodeUnknownSync(
  ScheduledTaskListWebhookDeliveriesResult,
);
const decodeQueuedWebhookDelivery = Schema.decodeUnknownSync(
  ScheduledTaskWebhookQueuedDeliveryResult,
);
const decodeKnownWebhookOutcome = Schema.decodeUnknownOption(ScheduledTaskWebhookDeliveryOutcome);

const scheduledTaskListeners = new WeakMap<Wire, Set<ScheduledTasksListener>>();
const latestTasksByWire = new WeakMap<Wire, ReadonlyArray<ScheduledTaskType>>();

function addScheduledTaskListener(wire: Wire, listener: ScheduledTasksListener): () => void {
  let listeners = scheduledTaskListeners.get(wire);
  if (!listeners) {
    listeners = new Set();
    scheduledTaskListeners.set(wire, listeners);
  }
  listeners.add(listener);
  return () => {
    const current = scheduledTaskListeners.get(wire);
    if (!current) return;
    current.delete(listener);
    if (current.size === 0) scheduledTaskListeners.delete(wire);
  };
}

function publishScheduledTasks(wire: Wire, tasks: ReadonlyArray<ScheduledTaskType>): void {
  latestTasksByWire.set(wire, tasks);
  const listeners = scheduledTaskListeners.get(wire);
  if (!listeners || listeners.size === 0) return;
  const snapshot: ScheduledTaskListResultType = { tasks };
  for (const listener of [...listeners]) {
    listener(snapshot);
  }
}

function publishUpdatedScheduledTask(wire: Wire, task: ScheduledTaskType): void {
  const previous = latestTasksByWire.get(wire);
  if (!previous) {
    publishScheduledTasks(wire, [task]);
    return;
  }
  let replaced = false;
  const next = previous.map((existing) => {
    if (existing.id === task.id) {
      replaced = true;
      return task;
    }
    return existing;
  });
  publishScheduledTasks(wire, replaced ? next : [...next, task]);
}

function wireDetail(error: unknown, fallback: string): string {
  if (error instanceof Goat2CommandError || error instanceof Goat2WireError) {
    return error.message || fallback;
  }
  if (error instanceof Goat2WireClosedError || error instanceof Goat2ResultUnknownError) {
    return error.reason || fallback;
  }
  if (error instanceof Error && error.message.trim().length > 0) return error.message;
  return fallback;
}

function normalizeIsoOrNull(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function mapRunDispatchStatus(raw: string): ScheduledTaskRun["dispatchStatus"] {
  if (raw === "dispatching" || raw === "accepted" || raw === "failed" || raw === "unknown") {
    return raw;
  }
  return "unknown";
}

function mapRunStatus(raw: string): ScheduledTaskRun["status"] {
  if (raw === "succeeded") return "completed";
  if (
    raw === "dispatching" ||
    raw === "queued" ||
    raw === "running" ||
    raw === "completed" ||
    raw === "failed" ||
    raw === "interrupted" ||
    raw === "cancelled" ||
    raw === "rolled_back" ||
    raw === "unknown"
  ) {
    return raw;
  }
  return "unknown";
}

function mapSchedule(schedule: Goat2ScheduledTaskSchedule): V1ScheduledTaskSchedule {
  if (schedule.type === "app_event") {
    throw new Error("App event schedules are unavailable in the legacy view.");
  }
  if (schedule.type === "mcp_event" || schedule.type === "thread_event") {
    // The host leaves these out of the app task list; never show one as another kind.
    throw new Error("This app cannot show event-triggered routines yet.");
  }
  if (schedule.type === "interval") {
    return {
      type: "interval",
      everyMs: Math.max(1, Math.floor(schedule.everyMs)),
    };
  }
  if (schedule.type === "fixed_time") {
    const weekdays = schedule.weekdays?.filter(
      (day) => Number.isInteger(day) && day >= 0 && day <= 6,
    );
    return {
      type: "fixed_time",
      timeOfDay: schedule.timeOfDay,
      ...(weekdays !== undefined ? { weekdays } : {}),
    };
  }
  const signature = schedule.signature
    ? {
        header: schedule.signature.header.trim() || "x-signature",
        encoding: schedule.signature.encoding === "base64" ? ("base64" as const) : ("hex" as const),
        prefix: schedule.signature.prefix ?? "",
        ...(schedule.signature.required === true ? { required: true as const } : {}),
        ...(schedule.signature.secretSet ? { secretSet: true } : {}),
        ...(typeof schedule.signature.scheme === "string"
          ? { scheme: schedule.signature.scheme }
          : {}),
      }
    : null;
  const filters = schedule.filters
    ?.map((filter) => Option.getOrUndefined(decodeWebhookFilterOption(filter)))
    .filter((entry): entry is NonNullable<typeof entry> => entry !== undefined);
  return {
    type: "webhook",
    signature,
    ...(schedule.maxDeliveryAgeMinutes !== undefined
      ? { maxDeliveryAgeMinutes: schedule.maxDeliveryAgeMinutes }
      : {}),
    ...(schedule.dedupe !== undefined ? { dedupe: schedule.dedupe } : {}),
    ...(filters !== undefined ? { filters } : {}),
    ...(schedule.allowChecksWithoutPullRequest !== undefined
      ? { allowChecksWithoutPullRequest: schedule.allowChecksWithoutPullRequest }
      : {}),
  };
}

function mapLastRun(run: ScheduledTaskLastRun | null): ScheduledTaskRun | undefined {
  if (!run) return undefined;
  const requestedAt = normalizeIsoOrNull(run.requestedAt) ?? FALLBACK_ISO;
  const dispatchedAt = normalizeIsoOrNull(run.dispatchedAt);
  const completedAt = normalizeIsoOrNull(run.completedAt);
  return {
    firingId: CommandId.make(run.firingId.trim() || "firing"),
    dispatchStatus: mapRunDispatchStatus(run.dispatchStatus),
    status: mapRunStatus(run.status),
    threadId: run.threadId && run.threadId.trim().length > 0 ? ThreadId.make(run.threadId) : null,
    runId: run.runId && run.runId.trim().length > 0 ? RunId.make(run.runId) : null,
    requestedAt,
    dispatchedAt,
    startedAt: dispatchedAt ?? requestedAt,
    completedAt,
  };
}

function mapWebhookEndpoint(view: ScheduledTaskView): ScheduledTaskWebhookEndpoint | undefined {
  if (view.schedule.type !== "webhook") return undefined;
  const url = normalizeIsoOrNull(view.webhookUrl);
  const unavailableReason = Option.getOrUndefined(
    decodeWebhookUnavailableReasonOption(view.webhookUrlUnavailableReason),
  );
  return {
    path: url ?? `/v1/hooks/${view.scheduledTaskId}`,
    url,
    ...(unavailableReason !== undefined ? { urlUnavailableReason: unavailableReason } : {}),
    hasSecret: view.webhookSignature !== null || view.webhookSignatureSecretRef !== null,
  };
}

/** Whether the legacy app routine adapter can show this task's schedule kind. */
export function isAppScheduleView(view: ScheduledTaskView): boolean {
  return (
    view.schedule.type !== "app_event" &&
    view.schedule.type !== "mcp_event" &&
    view.schedule.type !== "thread_event"
  );
}

function webhookCaptureMode(view: ScheduledTaskView): boolean | undefined {
  if (typeof view.captureMode === "boolean") return view.captureMode;
  return view.schedule.type === "webhook" && typeof view.schedule.captureMode === "boolean"
    ? view.schedule.captureMode
    : undefined;
}

function mapWebhookDeliverySummary(row: Goat2ScheduledTaskWebhookDelivery) {
  return {
    id: row.id,
    taskId: row.taskId,
    receivedAt: row.receivedAt,
    method: row.method,
    contentType: row.contentType ?? null,
    bodyBytes: Number.isFinite(row.bodyBytes)
      ? Math.max(0, Math.floor(row.bodyBytes))
      : row.bodyBytes,
    outcome: row.outcome,
    signatureVerified: row.signatureVerified,
    ...(typeof row.pendingWindow === "boolean" ? { pendingWindow: row.pendingWindow } : {}),
    ...(typeof row.firingAccepted === "boolean" ? { firingAccepted: row.firingAccepted } : {}),
    missingFields: row.missingFields ?? [],
    error: row.error ?? null,
  };
}

function mapWebhookDelivery(row: Goat2ScheduledTaskWebhookDelivery) {
  return {
    ...mapWebhookDeliverySummary(row),
    query: row.query ?? "",
    headers: row.headers ?? {},
    body: row.body ?? "",
    bodyTruncated: row.bodyTruncated ?? false,
    renderedPrompt: row.renderedPrompt ?? null,
  };
}

export function adaptGoat2ScheduledTaskView(view: ScheduledTaskView): ScheduledTaskType {
  const id = ScheduledTaskId.make(view.scheduledTaskId.trim() || "scheduled-task");
  const title = view.title.trim() || view.scheduledTaskId.trim() || "Routine";
  const prompt = view.prompt.trim() || title;
  const projectId = ProjectId.make(view.projectId.trim() || "default");
  const threadId =
    view.boundThreadId && view.boundThreadId.trim().length > 0
      ? ThreadId.make(view.boundThreadId.trim())
      : null;
  const threadMode = view.freshSession
    ? "fresh_session"
    : threadId !== null
      ? "continue"
      : "new_thread";
  const lastRunAt = normalizeIsoOrNull(view.lastRunAt);
  const nextRunAt = normalizeIsoOrNull(view.nextRunAt);
  const anchorTimestamp = lastRunAt ?? nextRunAt ?? FALLBACK_ISO;
  const lastRun = mapLastRun(view.lastRun);
  const webhook = mapWebhookEndpoint(view);
  const captureMode = webhookCaptureMode(view);
  const webhookPath = view.webhookPath?.trim();
  const recentRuns = view.recentRuns.map((run) => ({
    firingId: CommandId.make(run.firingId.trim() || "firing"),
    ...(run.threadId && run.threadId.trim().length > 0
      ? { taskThreadId: ThreadId.make(run.threadId.trim()) }
      : {}),
    status: mapRunStatus(run.status),
    requestedAt: normalizeIsoOrNull(run.requestedAt) ?? FALLBACK_ISO,
    completedAt: normalizeIsoOrNull(run.completedAt),
    ...(run.dispatchStatus === "failed" ? { dispatchFailed: true as const } : {}),
  }));

  return decodeScheduledTask({
    ...(view.routineMode === "check_in" || view.routineMode === "work"
      ? { routineMode: view.routineMode }
      : {}),
    id,
    title,
    prompt,
    enabled: view.enabled,
    notificationPolicy: view.notificationPolicy,
    schedule: mapSchedule(view.schedule),
    projectId,
    threadId,
    threadMode,
    workspaceStrategy: { type: "root" },
    modelSelection: { instanceId: DEFAULT_MODEL_INSTANCE, model: "default" },
    runtimeMode: "full-access",
    interactionMode: "default",
    createdBy: "user",
    creationSource: "server",
    createdAt: anchorTimestamp,
    updatedAt: anchorTimestamp,
    nextRunAt,
    lastRunAt,
    lastRunStatus: view.lastRunStatus,
    ...(lastRun !== undefined ? { lastRun } : {}),
    lastRunError: view.lastRunError,
    runCount: Math.max(0, Math.floor(view.runCount)),
    ...(webhook !== undefined ? { webhook } : {}),
    ...(typeof view.webhookAuth === "string" ? { webhookAuth: view.webhookAuth } : {}),
    ...(webhookPath ? { webhookPath } : {}),
    ...(captureMode !== undefined ? { captureMode } : {}),
    ...(view.recentRunsIncomplete ? { recentRunsIncomplete: true as const } : {}),
    ...(recentRuns.length > 0 ? { recentRuns } : {}),
  });
}

export function listGoat2ScheduledTasks(
  wire: Wire,
  _input?: ScheduledTaskListInput,
): Effect.Effect<ScheduledTaskListResultType, ScheduledTaskError> {
  return wire.command({ type: "list_scheduled_tasks" }).pipe(
    Effect.flatMap((value) => {
      const views = value?.scheduledTasks;
      if (!views) {
        return Effect.fail(
          new ScheduledTaskError({
            message: "Host did not return scheduled tasks.",
          }),
        );
      }
      return Effect.try({
        try: () =>
          decodeScheduledTaskList({
            // App event routines use raw frames in the web UI, and the host leaves mcp_event /
            // thread_event routines out of the app task list; skip any that arrive anyway.
            tasks: views.filter(isAppScheduleView).map(adaptGoat2ScheduledTaskView),
          }),
        catch: (cause) =>
          new ScheduledTaskError({
            message: wireDetail(cause, "Could not decode scheduled tasks."),
            cause,
          }),
      });
    }),
    Effect.tap((result) => Effect.sync(() => publishScheduledTasks(wire, result.tasks))),
    Effect.mapError((error) =>
      error instanceof ScheduledTaskError
        ? error
        : new ScheduledTaskError({
            message: wireDetail(error, "Could not load scheduled tasks."),
            cause: error,
          }),
    ),
  );
}

export function subscribeGoat2ScheduledTasks(
  wire: Wire,
  input?: ScheduledTaskListInput,
  options: Goat2ScheduledTasksSubscribeOptions = {},
): Stream.Stream<ScheduledTaskListResultType, ScheduledTaskError> {
  const pollIntervalMs = options.pollIntervalMs ?? DEFAULT_SCHEDULED_TASKS_POLL_INTERVAL_MS;
  return Stream.callback<ScheduledTaskListResultType, ScheduledTaskError>(
    (queue) =>
      Effect.gen(function* () {
        const initial = yield* listGoat2ScheduledTasks(wire, input);
        let lastSignature = snapshotSignature(initial.tasks);
        Queue.offerUnsafe(queue, initial);
        const unregister = yield* Effect.acquireRelease(
          Effect.sync(() =>
            addScheduledTaskListener(wire, (next) => {
              const nextSignature = snapshotSignature(next.tasks);
              if (nextSignature === lastSignature) return;
              lastSignature = nextSignature;
              Queue.offerUnsafe(queue, next);
            }),
          ),
          (release) => Effect.sync(release),
        );
        const pollFiber =
          pollIntervalMs > 0 && Number.isFinite(pollIntervalMs)
            ? yield* Effect.forkScoped(
                Effect.gen(function* () {
                  while (true) {
                    yield* Effect.sleep(Duration.millis(pollIntervalMs));
                    const result = yield* listGoat2ScheduledTasks(wire, input).pipe(Effect.result);
                    if (result._tag === "Failure") {
                      const cause = result.failure.cause;
                      if (
                        cause instanceof Goat2WireClosedError ||
                        cause instanceof Goat2WireError
                      ) {
                        return;
                      }
                      // Transient command error: keep live subscription alive and retry next tick.
                    }
                  }
                }),
              )
            : undefined;
        yield* Effect.forkScoped(
          wire.closed.pipe(
            Effect.catch((error) =>
              Effect.gen(function* () {
                unregister();
                if (pollFiber) {
                  yield* Fiber.interrupt(pollFiber);
                }
                Queue.failCauseUnsafe(
                  queue,
                  Cause.fail(
                    new ScheduledTaskError({
                      message: wireDetail(error, "GOAT 2 wire closed"),
                      cause: error,
                    }),
                  ),
                );
              }),
            ),
          ),
        );
      }),
    { bufferSize: Infinity },
  );
}

/**
 * Pause or resume a scheduled task via an enabled-only `update_scheduled_task` command.
 * Never sends non-`enabled` fields because phone sockets strictly enforce enabled-only updates.
 */
export function setGoat2ScheduledTaskEnabled(
  wire: Wire,
  input: ScheduledTaskSetEnabledInput,
): Effect.Effect<ScheduledTaskMutationResult, ScheduledTaskError> {
  return wire
    .command({
      type: "update_scheduled_task",
      scheduledTaskId: input.id,
      enabled: input.enabled,
    })
    .pipe(
      Effect.flatMap((value) => {
        const view = value?.scheduledTask;
        if (!view) {
          return Effect.fail(
            new ScheduledTaskError({
              taskId: input.id,
              message: "Host did not return the updated scheduled task.",
            }),
          );
        }
        return Effect.try({
          try: () => adaptGoat2ScheduledTaskView(view),
          catch: (cause) =>
            new ScheduledTaskError({
              taskId: input.id,
              message: wireDetail(cause, "Could not decode the updated scheduled task."),
              cause,
            }),
        });
      }),
      Effect.tap((task) => Effect.sync(() => publishUpdatedScheduledTask(wire, task))),
      Effect.map((task): ScheduledTaskMutationResult => ({ task })),
      Effect.mapError((error) =>
        error instanceof ScheduledTaskError
          ? error
          : new ScheduledTaskError({
              taskId: input.id,
              message: wireDetail(error, "Could not update routine status."),
              cause: error,
            }),
      ),
    );
}

export function runGoat2ScheduledTaskNow(
  wire: Wire,
  input: ScheduledTaskRunNowInput,
): Effect.Effect<ScheduledTaskRunNowResult, ScheduledTaskError> {
  return wire
    .command({
      type: "run_scheduled_task",
      scheduledTaskId: input.id,
    })
    .pipe(
      Effect.flatMap((value) => {
        const runResult = value?.scheduledTaskRun;
        if (!runResult) {
          return Effect.fail(
            new ScheduledTaskError({
              taskId: input.id,
              message: "Host did not return a run result.",
            }),
          );
        }
        return Effect.try({
          try: () => adaptGoat2ScheduledTaskView(runResult.task),
          catch: (cause) =>
            new ScheduledTaskError({
              taskId: input.id,
              message: wireDetail(cause, "Could not decode the triggered scheduled task."),
              cause,
            }),
        });
      }),
      Effect.tap((task) =>
        Effect.sync(() => publishUpdatedScheduledTask(wire, task)).pipe(
          Effect.andThen(listGoat2ScheduledTasks(wire).pipe(Effect.catch(() => Effect.void))),
        ),
      ),
      Effect.map((task): ScheduledTaskRunNowResult => ({ task })),
      Effect.mapError((error) =>
        error instanceof ScheduledTaskError
          ? error
          : new ScheduledTaskError({
              taskId: input.id,
              message: wireDetail(error, "Could not start routine run."),
              cause: error,
            }),
      ),
    );
}

function scheduledTaskFromValue(
  view: ScheduledTaskView | undefined,
  taskId: ScheduledTaskId | undefined,
  missing: string,
): Effect.Effect<ScheduledTaskType, ScheduledTaskError> {
  if (!view) {
    return Effect.fail(
      new ScheduledTaskError({ ...(taskId !== undefined ? { taskId } : {}), message: missing }),
    );
  }
  return Effect.try({
    try: () => adaptGoat2ScheduledTaskView(view),
    catch: (cause) =>
      new ScheduledTaskError({
        ...(taskId !== undefined ? { taskId } : {}),
        message: wireDetail(cause, "Could not decode the scheduled task."),
        cause,
      }),
  });
}

function mutationError(taskId: ScheduledTaskId | undefined, fallback: string) {
  return (error: unknown): ScheduledTaskError =>
    error instanceof ScheduledTaskError
      ? error
      : new ScheduledTaskError({
          ...(taskId !== undefined ? { taskId } : {}),
          message: wireDetail(error, fallback),
          cause: error,
        });
}

/**
 * The GOAT 2 trigger for a routine editor's schedule. A webhook trigger is sent bare (no signature,
 * secret or secret reference from the phone); GOAT 2 hosts refuse webhook schedules on create and
 * update today, and the host's refusal text is what the person sees.
 */
export function toGoat2ScheduleInput(
  schedule: ScheduledTaskUpsertInput["schedule"] | ScheduledTaskType["schedule"],
): Goat2ScheduledTaskSchedule {
  if (schedule.type === "interval") {
    return { type: "interval", everyMs: schedule.everyMs };
  }
  if (schedule.type === "fixed_time") {
    return {
      type: "fixed_time",
      timeOfDay: schedule.timeOfDay,
      ...(schedule.weekdays !== undefined ? { weekdays: [...schedule.weekdays] } : {}),
    };
  }
  if (schedule.type === "webhook") return { type: "webhook" };
  // Never a webhook stand-in: an app event (or unknown) trigger would be saved as the wrong kind.
  throw new Error(UNSUPPORTED_UPSERT_SCHEDULE);
}

const UNSUPPORTED_UPSERT_SCHEDULE =
  "Routines with an app event trigger are created and edited in GOAT desktop settings.";

/** Whether this adapter can send the editor's trigger (interval, fixed time or webhook). */
function isUpsertSchedule(schedule: { readonly type: string }): boolean {
  return (
    schedule.type === "interval" || schedule.type === "fixed_time" || schedule.type === "webhook"
  );
}

/**
 * What a phone sees instead of an inline team-routine body (Rust
 * `goat2_host_ports::scheduled_tasks::edit::TEAM_ROUTINE_REDACTED_PROMPT`). Never sent back as a prompt.
 */
const TEAM_ROUTINE_REDACTED_PROMPT = "[team routine definition available on desktop]";

/**
 * The fields of an edit that differ from the routine as this phone last saw it. A phone's view of a
 * team routine carries a placeholder prompt, so an edit that sent every field would overwrite the
 * definition; an unchanged field is left out (absent keeps the stored value on the host).
 */
function changedUpdateFields(
  input: ScheduledTaskUpsertInput,
  current: ScheduledTaskType | undefined,
  schedule: Goat2ScheduledTaskSchedule,
) {
  const sameSchedule =
    current !== undefined &&
    JSON.stringify(toGoat2ScheduleInput(current.schedule)) === JSON.stringify(schedule);
  const promptChanged =
    input.prompt !== TEAM_ROUTINE_REDACTED_PROMPT &&
    (current === undefined || input.prompt !== current.prompt);
  return {
    ...(current === undefined || input.title !== current.title ? { title: input.title } : {}),
    ...(promptChanged ? { prompt: input.prompt } : {}),
    ...(sameSchedule ? {} : { schedule }),
    ...(current === undefined || input.enabled !== current.enabled
      ? { enabled: input.enabled }
      : {}),
    ...(input.notificationPolicy !== undefined &&
    (current === undefined || input.notificationPolicy !== current.notificationPolicy)
      ? { notificationPolicy: input.notificationPolicy }
      : {}),
  };
}

/**
 * Create (no id) or edit (id) a routine on a GOAT 2 host from a paired phone: create_scheduled_task
 * or update_scheduled_task. The host admits these for owner phones holding orchestration:operate and
 * settings:write (HostStatus.mobileRoutineCrud). Gate scripts and fresh sessions are never sent from
 * here: the host keeps gate scripts local-UI only and refuses fresh sessions over the socket.
 */
export function upsertGoat2ScheduledTask(
  wire: Wire,
  input: ScheduledTaskUpsertInput,
): Effect.Effect<ScheduledTaskMutationResult, ScheduledTaskError> {
  // Refused before any frame: the legacy result cannot carry an app event trigger either.
  if (!isUpsertSchedule(input.schedule)) {
    return Effect.fail(
      new ScheduledTaskError({
        ...(input.id !== undefined ? { taskId: input.id } : {}),
        message: UNSUPPORTED_UPSERT_SCHEDULE,
      }),
    );
  }
  const schedule = toGoat2ScheduleInput(input.schedule);
  const notification =
    input.notificationPolicy !== undefined ? { notificationPolicy: input.notificationPolicy } : {};
  // The task as the editor loaded it, else as this phone last saw it.
  const current =
    input.id === undefined
      ? undefined
      : (input.baselineTask ?? latestTasksByWire.get(wire)?.find((task) => task.id === input.id));
  const unbind = input.unbindThread === true || input.threadId === null;
  const bound = unbind
    ? input.id !== undefined && (current === undefined || current.threadId !== null)
      ? { boundThreadId: null }
      : {}
    : input.threadId !== undefined && input.threadId !== current?.threadId
      ? { boundThreadId: input.threadId }
      : {};
  const command =
    input.id === undefined
      ? wire.command({
          type: "create_scheduled_task",
          projectId: input.projectId,
          title: input.title,
          prompt: input.prompt,
          schedule,
          enabled: input.enabled,
          ...notification,
          ...(bound.boundThreadId ? { boundThreadId: bound.boundThreadId } : {}),
        })
      : wire.command({
          type: "update_scheduled_task",
          scheduledTaskId: input.id,
          ...changedUpdateFields(input, current, schedule),
          ...bound,
        });
  return command.pipe(
    Effect.flatMap((value) =>
      scheduledTaskFromValue(
        value?.scheduledTask,
        input.id,
        "Host did not return the saved scheduled task.",
      ),
    ),
    Effect.tap((task) => Effect.sync(() => publishUpdatedScheduledTask(wire, task))),
    Effect.map((task): ScheduledTaskMutationResult => ({ task })),
    Effect.mapError(mutationError(input.id, "Could not save routine.")),
  );
}

/** Permanently delete a routine on a GOAT 2 host (delete_scheduled_task) and drop it from the live list. */
export function deleteGoat2ScheduledTask(
  wire: Wire,
  input: ScheduledTaskDeleteInput,
): Effect.Effect<ScheduledTaskDeleteResult, ScheduledTaskError> {
  return wire.command({ type: "delete_scheduled_task", scheduledTaskId: input.id }).pipe(
    Effect.flatMap((value) =>
      value?.scheduledTaskDeleted === true
        ? Effect.void
        : Effect.fail(
            new ScheduledTaskError({
              taskId: input.id,
              message: "Host did not confirm the deletion.",
            }),
          ),
    ),
    Effect.tap(() =>
      Effect.sync(() => {
        const previous = latestTasksByWire.get(wire);
        if (previous) {
          publishScheduledTasks(
            wire,
            previous.filter((task) => task.id !== input.id),
          );
        }
      }),
    ),
    Effect.map((): ScheduledTaskDeleteResult => ({ id: input.id })),
    Effect.mapError(mutationError(input.id, "Could not delete routine.")),
  );
}

/**
 * Give a signed webhook routine a new signing secret (rotate_scheduled_task_webhook_token; the URL
 * token is rotated by rotateGoat2WebhookToken). webhookSecretOnce is the new secret, present only in the
 * reply to the request that minted it; it is passed straight to the caller and never kept here, so
 * the live list, caches and logs never hold it. A repeat answers secretAlreadyRevealed: true.
 */
export function rotateGoat2ScheduledTaskWebhookSecret(
  wire: Wire,
  input: ScheduledTaskRotateWebhookTokenInput,
): Effect.Effect<ScheduledTaskRotateWebhookSecretResult, ScheduledTaskError> {
  return wire
    .command({ type: "rotate_scheduled_task_webhook_token", scheduledTaskId: input.id })
    .pipe(
      Effect.flatMap((value) => {
        const rotation = value?.scheduledTaskWebhookRotation;
        return scheduledTaskFromValue(
          rotation?.task,
          input.id,
          "Host did not return the rotated scheduled task.",
        ).pipe(
          Effect.map(
            (task): ScheduledTaskRotateWebhookSecretResult => ({
              task,
              ...(rotation?.webhookSecretOnce !== undefined
                ? { webhookSecretOnce: rotation.webhookSecretOnce }
                : {}),
              secretAlreadyRevealed: rotation?.secretAlreadyRevealed ?? true,
            }),
          ),
        );
      }),
      Effect.tap((result) => Effect.sync(() => publishUpdatedScheduledTask(wire, result.task))),
      Effect.mapError(mutationError(input.id, "Could not rotate the webhook signing secret.")),
    );
}

function scheduledTaskFailure(error: unknown, taskId: ScheduledTaskId, fallback: string) {
  return error instanceof ScheduledTaskError
    ? error
    : new ScheduledTaskError({
        taskId,
        message: wireDetail(error, fallback),
        cause: error,
      });
}

/**
 * `acceptAnyOutcome` is not a host frame field. Absent or false drops outcomes this
 * contract's closed list does not name, matching the server's behavior for older clients.
 */
export function listGoat2WebhookDeliveries(
  wire: Wire,
  input: ScheduledTaskListWebhookDeliveriesInput,
): Effect.Effect<ScheduledTaskListWebhookDeliveriesResultType, ScheduledTaskError> {
  return wire
    .command({
      type: "list_webhook_deliveries",
      scheduledTaskId: input.id,
    })
    .pipe(
      Effect.flatMap((value) => {
        const rows = value?.webhookDeliveries;
        if (!rows) {
          return Effect.fail(
            new ScheduledTaskError({
              taskId: input.id,
              message: "Host did not return webhook deliveries.",
            }),
          );
        }
        const acceptAny = input.acceptAnyOutcome === true;
        return Effect.try({
          try: () =>
            decodeWebhookDeliveryList({
              deliveries: rows
                .filter((row) => acceptAny || Option.isSome(decodeKnownWebhookOutcome(row.outcome)))
                .map(mapWebhookDeliverySummary),
            }),
          catch: (cause) =>
            new ScheduledTaskError({
              taskId: input.id,
              message: wireDetail(cause, "Could not decode webhook deliveries."),
              cause,
            }),
        });
      }),
      Effect.mapError((error) =>
        scheduledTaskFailure(error, input.id, "Could not load webhook deliveries."),
      ),
    );
}

export function getGoat2WebhookDelivery(
  wire: Wire,
  input: ScheduledTaskGetWebhookDeliveryInput,
): Effect.Effect<ScheduledTaskGetWebhookDeliveryResult, ScheduledTaskError> {
  return wire
    .command({
      type: "list_webhook_deliveries",
      scheduledTaskId: input.id,
      deliveryId: input.deliveryId,
    })
    .pipe(
      Effect.flatMap((value) => {
        const rows = value?.webhookDeliveries;
        const row =
          rows?.find((entry) => entry.id === input.deliveryId) ??
          (rows?.length === 1 ? rows[0] : undefined);
        if (!row) {
          return Effect.fail(
            new ScheduledTaskError({
              taskId: input.id,
              message: "Host did not return the webhook delivery.",
            }),
          );
        }
        return Effect.try({
          try: () => ({ delivery: decodeWebhookDelivery(mapWebhookDelivery(row)) }),
          catch: (cause) =>
            new ScheduledTaskError({
              taskId: input.id,
              message: wireDetail(cause, "Could not decode the webhook delivery."),
              cause,
            }),
        });
      }),
      Effect.mapError((error) =>
        scheduledTaskFailure(error, input.id, "Could not load the webhook delivery."),
      ),
    );
}

export function rotateGoat2WebhookToken(
  wire: Wire,
  input: ScheduledTaskRotateWebhookTokenInput,
): Effect.Effect<ScheduledTaskMutationResult, ScheduledTaskError> {
  return wire
    .command({
      type: "rotate_webhook_token",
      scheduledTaskId: input.id,
    })
    .pipe(
      Effect.flatMap((value) => {
        const view = value?.scheduledTask;
        if (!view) {
          return Effect.fail(
            new ScheduledTaskError({
              taskId: input.id,
              message: "Host did not return the updated scheduled task.",
            }),
          );
        }
        return Effect.try({
          try: () => adaptGoat2ScheduledTaskView(view),
          catch: (cause) =>
            new ScheduledTaskError({
              taskId: input.id,
              message: wireDetail(cause, "Could not decode the updated scheduled task."),
              cause,
            }),
        });
      }),
      Effect.tap((task) => Effect.sync(() => publishUpdatedScheduledTask(wire, task))),
      Effect.map((task): ScheduledTaskMutationResult => ({ task })),
      Effect.mapError((error) =>
        scheduledTaskFailure(error, input.id, "Could not rotate the webhook token."),
      ),
    );
}

function queuedWebhookDelivery(
  wire: Wire,
  taskId: ScheduledTaskId,
  body:
    | { type: "test_webhook_task"; scheduledTaskId: string; body?: string }
    | { type: "replay_webhook_delivery"; scheduledTaskId: string; deliveryId: string },
  missing: string,
  fallback: string,
): Effect.Effect<ScheduledTaskWebhookQueuedDeliveryResultType, ScheduledTaskError> {
  return wire.command(body).pipe(
    Effect.flatMap((value) => {
      const deliveryId = value?.webhookDeliveryId;
      if (!deliveryId) {
        return Effect.fail(new ScheduledTaskError({ taskId, message: missing }));
      }
      return Effect.try({
        try: () => decodeQueuedWebhookDelivery({ deliveryId }),
        catch: (cause) =>
          new ScheduledTaskError({
            taskId,
            message: wireDetail(cause, "Could not decode the webhook delivery id."),
            cause,
          }),
      });
    }),
    Effect.mapError((error) => scheduledTaskFailure(error, taskId, fallback)),
  );
}

export function testGoat2Webhook(
  wire: Wire,
  input: ScheduledTaskTestWebhookInput,
): Effect.Effect<ScheduledTaskWebhookQueuedDeliveryResultType, ScheduledTaskError> {
  return queuedWebhookDelivery(
    wire,
    input.id,
    {
      type: "test_webhook_task",
      scheduledTaskId: input.id,
      ...(input.body !== undefined ? { body: input.body } : {}),
    },
    "Host did not return a webhook delivery id.",
    "Could not test the webhook.",
  );
}

export function replayGoat2WebhookDelivery(
  wire: Wire,
  input: ScheduledTaskReplayWebhookDeliveryInput,
): Effect.Effect<ScheduledTaskWebhookQueuedDeliveryResultType, ScheduledTaskError> {
  return queuedWebhookDelivery(
    wire,
    input.id,
    {
      type: "replay_webhook_delivery",
      scheduledTaskId: input.id,
      deliveryId: input.deliveryId,
    },
    "Host did not return a webhook delivery id.",
    "Could not replay the webhook delivery.",
  );
}

function appEventCommand(
  wire: Wire,
  command:
    | { type: "list_app_event_catalog" }
    | { type: "list_app_event_attempts"; scheduledTaskId: string }
    | { type: "test_app_event_task"; scheduledTaskId: string; text?: string },
  kind: "catalog" | "attempts" | "attempt",
) {
  return wire.command(command).pipe(
    Effect.flatMap((value) =>
      Effect.try({
        try: () =>
          kind === "catalog"
            ? Schema.decodeUnknownSync(ScheduledTaskListAppEventCatalogResult)({
                catalog: value?.appEventCatalog,
              })
            : kind === "attempts"
              ? Schema.decodeUnknownSync(ScheduledTaskListAppEventAttemptsResult)({
                  attempts: value?.appEventAttempts,
                })
              : Schema.decodeUnknownSync(ScheduledTaskTestAppEventResult)({
                  attempt: value?.appEventAttempt,
                }),
        catch: (cause) =>
          new ScheduledTaskError({
            message: wireDetail(cause, "Could not decode app event response."),
            cause,
          }),
      }),
    ),
    Effect.mapError((error) =>
      error instanceof ScheduledTaskError
        ? error
        : new ScheduledTaskError({
            message: wireDetail(error, "App event request failed."),
            cause: error,
          }),
    ),
  );
}
export const listGoat2AppEventCatalog = (wire: Wire) =>
  appEventCommand(wire, { type: "list_app_event_catalog" }, "catalog");
export const listGoat2AppEventAttempts = (wire: Wire, input: { id: ScheduledTaskId }) =>
  appEventCommand(wire, { type: "list_app_event_attempts", scheduledTaskId: input.id }, "attempts");
export const testGoat2AppEvent = (wire: Wire, input: { id: ScheduledTaskId; text?: string }) =>
  appEventCommand(
    wire,
    {
      type: "test_app_event_task",
      scheduledTaskId: input.id,
      ...(input.text !== undefined ? { text: input.text } : {}),
    },
    "attempt",
  );

export const registerGoat2ScheduledTaskMethods = () => ({
  [WS_METHODS.scheduledTasksListAppEventCatalog]: (wire: Wire) => listGoat2AppEventCatalog(wire),
  [WS_METHODS.scheduledTasksListAppEventAttempts]: (wire: Wire, input: unknown) =>
    listGoat2AppEventAttempts(wire, input as { id: ScheduledTaskId }),
  [WS_METHODS.scheduledTasksTestAppEvent]: (wire: Wire, input: unknown) =>
    testGoat2AppEvent(wire, input as { id: ScheduledTaskId; text?: string }),
  [WS_METHODS.scheduledTasksList]: (wire: Wire, input: unknown) =>
    listGoat2ScheduledTasks(wire, input as ScheduledTaskListInput | undefined),
  [WS_METHODS.scheduledTasksSubscribe]: (wire: Wire, input: unknown) =>
    subscribeGoat2ScheduledTasks(wire, input as ScheduledTaskListInput | undefined),
  [WS_METHODS.scheduledTasksSetEnabled]: (wire: Wire, input: unknown) =>
    setGoat2ScheduledTaskEnabled(wire, input as ScheduledTaskSetEnabledInput),
  [WS_METHODS.scheduledTasksRunNow]: (wire: Wire, input: unknown) =>
    runGoat2ScheduledTaskNow(wire, input as ScheduledTaskRunNowInput),
  [WS_METHODS.scheduledTasksUpsert]: (wire: Wire, input: unknown) =>
    upsertGoat2ScheduledTask(wire, input as ScheduledTaskUpsertInput),
  [WS_METHODS.scheduledTasksDelete]: (wire: Wire, input: unknown) =>
    deleteGoat2ScheduledTask(wire, input as ScheduledTaskDeleteInput),
  [WS_METHODS.scheduledTasksRotateWebhookToken]: (wire: Wire, input: unknown) =>
    rotateGoat2WebhookToken(wire, input as ScheduledTaskRotateWebhookTokenInput),
  [WS_METHODS.scheduledTasksRotateWebhookSecret]: (wire: Wire, input: unknown) =>
    rotateGoat2ScheduledTaskWebhookSecret(wire, input as ScheduledTaskRotateWebhookTokenInput),
  [WS_METHODS.scheduledTasksListWebhookDeliveries]: (wire: Wire, input: unknown) =>
    listGoat2WebhookDeliveries(wire, input as ScheduledTaskListWebhookDeliveriesInput),
  [WS_METHODS.scheduledTasksGetWebhookDelivery]: (wire: Wire, input: unknown) =>
    getGoat2WebhookDelivery(wire, input as ScheduledTaskGetWebhookDeliveryInput),
  [WS_METHODS.scheduledTasksTestWebhook]: (wire: Wire, input: unknown) =>
    testGoat2Webhook(wire, input as ScheduledTaskTestWebhookInput),
  [WS_METHODS.scheduledTasksReplayWebhookDelivery]: (wire: Wire, input: unknown) =>
    replayGoat2WebhookDelivery(wire, input as ScheduledTaskReplayWebhookDeliveryInput),
});
