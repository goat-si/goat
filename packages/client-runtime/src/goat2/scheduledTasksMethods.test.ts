import { describe, expect, it } from "@effect/vitest";
import { EnvironmentId, ScheduledTaskError, ScheduledTaskId, WS_METHODS } from "@goat2/contracts";
import type { ScheduledTaskView } from "@goat2/contracts-rs";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Stream from "effect/Stream";
import { Goat2PenConnectionTarget, type PreparedConnection } from "../connection/model.ts";
import {
  adaptGoat2ScheduledTaskView,
  isAppScheduleView,
  listGoat2ScheduledTasks,
  runGoat2ScheduledTaskNow,
  setGoat2ScheduledTaskEnabled,
  subscribeGoat2ScheduledTasks,
} from "./scheduledTasksMethods.ts";
import { makeGoat2RpcSession } from "./session.ts";
import { makeHostDouble } from "./testing/hostDouble.ts";
import { makeGoat2Wire } from "./wire.ts";

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);

const SAMPLE_VIEW: ScheduledTaskView = {
  routineMode: "check_in",
  scheduledTaskId: "task-morning",
  title: "Morning digest",
  prompt: "Summarize open pull requests and CI failures.",
  enabled: true,
  projectId: "proj-main",
  boundThreadId: "thr-bot-1",
  freshSession: false,
  schedule: { type: "fixed_time", timeOfDay: "09:00", weekdays: [1, 2, 3, 4, 5] },
  notificationPolicy: "failed_runs_only",
  nextRunAt: "2026-12-03T09:00:00.000Z",
  lastRunStatus: "succeeded",
  lastRun: {
    firingId: "fire-1",
    runId: "run-1",
    threadId: "thr-bot-1",
    status: "succeeded",
    dispatchStatus: "accepted",
    requestedAt: "2026-12-02T09:00:00.000Z",
    dispatchedAt: "2026-12-02T09:00:01.000Z",
    completedAt: "2026-12-02T09:01:00.000Z",
    error: null,
  },
  recentRuns: [
    {
      firingId: "fire-1",
      runId: "run-1",
      threadId: "thr-bot-1",
      status: "succeeded",
      dispatchStatus: "accepted",
      requestedAt: "2026-12-02T09:00:00.000Z",
      dispatchedAt: "2026-12-02T09:00:01.000Z",
      completedAt: "2026-12-02T09:01:00.000Z",
      error: null,
    },
  ],
  recentRunsIncomplete: false,
  lastRunError: null,
  runCount: 4,
  lastRunAt: "2026-12-02T09:00:00.000Z",
  webhookUrl: null,
  webhookUrlUnavailableReason: null,
  webhookSignature: null,
  webhookSignatureSecretRef: null,
};

const INTERVAL_VIEW: ScheduledTaskView = {
  ...SAMPLE_VIEW,
  routineMode: null,
  scheduledTaskId: "task-ci",
  title: "CI watchdog",
  prompt: "Check red pipelines",
  enabled: false,
  boundThreadId: null,
  freshSession: true,
  schedule: { type: "interval", everyMs: 900_000 },
  lastRunStatus: "failed",
  lastRun: null,
  recentRuns: [],
  lastRunError: "Provider exited with status 1",
  runCount: 2,
};

const WEBHOOK_VIEW: ScheduledTaskView = {
  ...SAMPLE_VIEW,
  routineMode: "work",
  scheduledTaskId: "task-hook",
  title: "PR webhook",
  prompt: "Review PR {{body.number}}",
  schedule: {
    type: "webhook",
    signature: { header: "x-hub-signature-256", encoding: "hex", prefix: "sha256=", secretSet: true },
    maxDeliveryAgeMinutes: 60,
    filters: [{ path: "body.action", op: "equals", value: "opened" }],
  },
  webhookUrl: "https://relay.example.test/hooks/task-hook",
  webhookSignature: "x-hub-signature-256",
};

const makePrepared = (): PreparedConnection => {
  const target = new Goat2PenConnectionTarget({
    environmentId: EnvironmentId.make("machine"),
    label: "Mac Studio",
    connectionId: "pen",
    nodeId: "node",
    noisePub: "key",
    relays: [],
    phoneKeyRef: "ref",
  });
  return {
    environmentId: target.environmentId,
    label: target.label,
    target,
    httpBaseUrl: "http://pen.invalid",
    socketUrl: "ws://pen.invalid/ws",
    httpAuthorization: null,
  };
};

describe("GOAT 2 scheduled task methods", () => {
  it("adapts fixed_time, interval, and webhook ScheduledTaskView records", () => {
    const fixed = adaptGoat2ScheduledTaskView(SAMPLE_VIEW);
    expect(fixed.id).toBe("task-morning");
    expect(fixed.routineMode).toBe("check_in");
    expect(fixed.threadId).toBe("thr-bot-1");
    expect(fixed.threadMode).toBe("continue");
    expect(fixed.schedule).toEqual({
      type: "fixed_time",
      timeOfDay: "09:00",
      weekdays: [1, 2, 3, 4, 5],
    });
    expect(fixed.lastRun?.status).toBe("completed");
    expect(fixed.recentRuns).toHaveLength(1);

    const interval = adaptGoat2ScheduledTaskView(INTERVAL_VIEW);
    expect(interval.id).toBe("task-ci");
    expect(interval.enabled).toBe(false);
    expect(interval.threadId).toBeNull();
    expect(interval.threadMode).toBe("fresh_session");
    expect(interval.schedule).toEqual({ type: "interval", everyMs: 900_000 });
    expect(interval.lastRunError).toBe("Provider exited with status 1");

    const webhook = adaptGoat2ScheduledTaskView(WEBHOOK_VIEW);
    expect(webhook.schedule.type).toBe("webhook");
    expect(webhook.webhook?.url).toBe("https://relay.example.test/hooks/task-hook");
    expect(webhook.webhook?.hasSecret).toBe(true);
  });

  it("skips mcp_event routines in lists and never adapts one as another kind", async () => {
    const mcpEvent: ScheduledTaskView = {
      ...INTERVAL_VIEW,
      scheduledTaskId: "task-mcp",
      schedule: { type: "mcp_event", server: "github", eventKind: "resources_updated" },
    };
    expect(isAppScheduleView(mcpEvent)).toBe(false);
    const threadEvent: ScheduledTaskView = {
      ...INTERVAL_VIEW,
      scheduledTaskId: "task-thread",
      schedule: { type: "thread_event", eventKind: "thread.completed" },
    };
    expect(isAppScheduleView(threadEvent)).toBe(false);
    expect(() => adaptGoat2ScheduledTaskView(threadEvent)).toThrow();
    expect(isAppScheduleView(SAMPLE_VIEW)).toBe(true);
    expect(() => adaptGoat2ScheduledTaskView(mcpEvent)).toThrow();
    const host = makeHostDouble({
      command: (frame) =>
        frame.type === "list_scheduled_tasks"
          ? { type: "command_result", ok: true, value: { scheduledTasks: [SAMPLE_VIEW, mcpEvent] } }
          : { type: "command_result", ok: true },
    });
    const listed = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          return yield* listGoat2ScheduledTasks(wire, {});
        }),
      ),
    );
    expect(listed.tasks.map((task) => task.id)).toEqual(["task-morning"]);
  });

  it("lists routines, sends enabled-only updates, and runs now while publishing live stream updates", async () => {
    let tasks = [SAMPLE_VIEW, INTERVAL_VIEW];
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "list_scheduled_tasks") {
          return { type: "command_result", ok: true, value: { scheduledTasks: tasks } };
        }
        if (frame.type === "update_scheduled_task") {
          const updated = {
            ...SAMPLE_VIEW,
            enabled: frame.enabled ?? SAMPLE_VIEW.enabled,
          };
          tasks = [updated, INTERVAL_VIEW];
          return { type: "command_result", ok: true, value: { scheduledTask: updated } };
        }
        if (frame.type === "run_scheduled_task") {
          const running: ScheduledTaskView = {
            ...tasks[0]!,
            lastRunStatus: "running",
            runCount: tasks[0]!.runCount + 1,
          };
          tasks = [running, INTERVAL_VIEW];
          return {
            type: "command_result",
            ok: true,
            value: {
              scheduledTaskRun: {
                scheduledTaskId: frame.scheduledTaskId,
                firingId: "fire-2",
                threadId: "thr-bot-1",
                link: null,
                runId: "run-2",
                dispatchStatus: "accepted",
                task: running,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const outcome = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const listed = yield* listGoat2ScheduledTasks(wire, {});
          const streamFiber = yield* Effect.forkChild(
            Stream.runCollect(subscribeGoat2ScheduledTasks(wire, {}).pipe(Stream.take(3))),
          );
          yield* Effect.yieldNow;
          yield* Effect.yieldNow;

          const paused = yield* setGoat2ScheduledTaskEnabled(wire, {
            id: ScheduledTaskId.make("task-morning"),
            enabled: false,
          });
          const triggered = yield* runGoat2ScheduledTaskNow(wire, {
            id: ScheduledTaskId.make("task-morning"),
          });
          const emissions = Array.from(yield* Fiber.join(streamFiber));
          return { listed, paused, triggered, emissions };
        }),
      ),
    );

    expect(outcome.listed.tasks).toHaveLength(2);
    expect(outcome.paused.task.enabled).toBe(false);
    expect(outcome.triggered.task.lastRunStatus).toBe("running");
    expect(outcome.triggered.task.runCount).toBe(5);
    expect(outcome.emissions).toHaveLength(3);
    expect(outcome.emissions[0]?.tasks[0]?.enabled).toBe(true);
    expect(outcome.emissions[1]?.tasks[0]?.enabled).toBe(false);
    expect(outcome.emissions[2]?.tasks[0]?.lastRunStatus).toBe("running");

    // Verify update_scheduled_task strictly sends ONLY enabled (no title/prompt/schedule/etc.).
    const updateFrame = host.sent.find((frame) => frame.type === "update_scheduled_task");
    expect(updateFrame).toBeDefined();
    expect(Object.keys(updateFrame!).sort()).toEqual([
      "clientRequestId",
      "enabled",
      "reqId",
      "scheduledTaskId",
      "type",
    ]);
    expect(updateFrame).toMatchObject({
      type: "update_scheduled_task",
      scheduledTaskId: "task-morning",
      enabled: false,
    });
  });

  it("wires operational routines through session.client and rejects desktop-only mutations without sending frames", async () => {
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "list_scheduled_tasks") {
          return { type: "command_result", ok: true, value: { scheduledTasks: [SAMPLE_VIEW] } };
        }
        if (frame.type === "update_scheduled_task") {
          return {
            type: "command_result",
            ok: true,
            value: { scheduledTask: { ...SAMPLE_VIEW, enabled: false } },
          };
        }
        if (frame.type === "run_scheduled_task") {
          return {
            type: "command_result",
            ok: true,
            value: {
              scheduledTaskRun: {
                scheduledTaskId: frame.scheduledTaskId,
                firingId: "fire-3",
                threadId: "thr-bot-1",
                link: null,
                runId: "run-3",
                dispatchStatus: "accepted",
                task: { ...SAMPLE_VIEW, lastRunStatus: "running" },
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const outcome = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const session = yield* makeGoat2RpcSession(makePrepared(), host.socket, {
            recordIdentity: false,
            subscribeProvidersOnConnect: false,
          });
          yield* session.ready;

          const listed = yield* session.client[WS_METHODS.scheduledTasksList]({});
          const live = Array.from(
            yield* Stream.runCollect(
              session.client[WS_METHODS.scheduledTasksSubscribe]({}).pipe(Stream.take(1)),
            ),
          );
          const paused = yield* session.client[WS_METHODS.scheduledTasksSetEnabled]({
            id: ScheduledTaskId.make("task-morning"),
            enabled: false,
          });
          const ran = yield* session.client[WS_METHODS.scheduledTasksRunNow]({
            id: ScheduledTaskId.make("task-morning"),
          });

          const upsertErr = yield* Effect.flip(
            session.client[WS_METHODS.scheduledTasksUpsert]({} as never),
          );
          const deleteErr = yield* Effect.flip(
            session.client[WS_METHODS.scheduledTasksDelete]({
              id: ScheduledTaskId.make("task-morning"),
            }),
          );
          const rotateErr = yield* Effect.flip(
            session.client[WS_METHODS.scheduledTasksRotateWebhookToken]({
              id: ScheduledTaskId.make("task-morning"),
            }),
          );
          return { listed, live, paused, ran, upsertErr, deleteErr, rotateErr };
        }),
      ),
    );

    expect(outcome.listed.tasks).toHaveLength(1);
    expect(outcome.live[0]?.tasks).toHaveLength(1);
    expect(outcome.paused.task.enabled).toBe(false);
    expect(outcome.ran.task.lastRunStatus).toBe("running");

    for (const err of [outcome.upsertErr, outcome.deleteErr, outcome.rotateErr]) {
      expect(err).toBeInstanceOf(ScheduledTaskError);
      expect(err.message).toContain("desktop");
    }
    expect(
      host.sent.some(
        (frame) =>
          frame.type === "create_scheduled_task" || frame.type === "delete_scheduled_task",
      ),
    ).toBe(false);
  });

  it("maps host command refusals and socket drops to ScheduledTaskError", async () => {
    const deniedHost = makeHostDouble({
      command: () => ({
        type: "command_result",
        ok: false,
        error: {
          code: "permission_denied",
          reason: "not_authorized",
          message: "this command is not allowed on a phone connection",
          retryable: false,
        },
      }),
    });

    const err = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(deniedHost.socket);
          return yield* Effect.flip(
            setGoat2ScheduledTaskEnabled(wire, {
              id: ScheduledTaskId.make("task-morning"),
              enabled: false,
            }),
          );
        }),
      ),
    );
    expect(err).toBeInstanceOf(ScheduledTaskError);
    expect(err.message).toContain("not allowed on a phone connection");

    const dropHost = makeHostDouble({
      command: (frame) =>
        frame.type === "list_scheduled_tasks"
          ? { type: "command_result", ok: true, value: { scheduledTasks: [SAMPLE_VIEW] } }
          : { type: "command_result", ok: true },
    });
    const streamErr = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(dropHost.socket);
          const fiber = yield* Effect.forkChild(
            Effect.flip(Stream.runCollect(subscribeGoat2ScheduledTasks(wire, {}))),
          );
          yield* Effect.yieldNow;
          yield* Effect.yieldNow;
          dropHost.drop(1006, "socket lost");
          return yield* Fiber.join(fiber);
        }),
      ),
    );
    expect(streamErr).toBeInstanceOf(ScheduledTaskError);
    expect(streamErr.message).toContain("socket lost");
  });

  it("refreshes active subscribers after runNow and still succeeds if follow-up list fails", async () => {
    let listCalls = 0;
    let listTasks: ScheduledTaskView[] = [SAMPLE_VIEW];
    let failNextList = false;

    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "list_scheduled_tasks") {
          listCalls += 1;
          if (failNextList) {
            failNextList = false;
            return {
              type: "command_result",
              ok: false,
              error: {
                code: "unavailable",
                reason: "busy",
                message: "temporary store lock",
                retryable: true,
              },
            };
          }
          return { type: "command_result", ok: true, value: { scheduledTasks: listTasks } };
        }
        if (frame.type === "run_scheduled_task") {
          const immediate: ScheduledTaskView = {
            ...SAMPLE_VIEW,
            lastRunStatus: "running",
            runCount: SAMPLE_VIEW.runCount + 1,
          };
          // Simulate host completing the run + advancing nextRunAt by the time follow-up list runs.
          listTasks = [
            {
              ...immediate,
              lastRunStatus: "succeeded",
              nextRunAt: "2026-12-04T09:00:00.000Z",
            },
          ];
          return {
            type: "command_result",
            ok: true,
            value: {
              scheduledTaskRun: {
                scheduledTaskId: frame.scheduledTaskId,
                firingId: "fire-run-refresh",
                threadId: "thr-bot-1",
                link: null,
                runId: "run-refresh",
                dispatchStatus: "accepted",
                task: immediate,
              },
            },
          };
        }
        return { type: "command_result", ok: true };
      },
    });

    const outcome = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const streamFiber = yield* Effect.forkChild(
            Stream.runCollect(
              subscribeGoat2ScheduledTasks(wire, {}, { pollIntervalMs: 0 }).pipe(Stream.take(3)),
            ),
          );
          yield* Effect.yieldNow;
          yield* Effect.yieldNow;

          const firstRun = yield* runGoat2ScheduledTaskNow(wire, {
            id: ScheduledTaskId.make("task-morning"),
          });
          const emissions = Array.from(yield* Fiber.join(streamFiber));

          // Now verify runNow still succeeds if the best-effort follow-up list fails.
          failNextList = true;
          const secondRun = yield* runGoat2ScheduledTaskNow(wire, {
            id: ScheduledTaskId.make("task-morning"),
          });
          return { firstRun, secondRun, emissions, listCalls };
        }),
      ),
    );

    expect(outcome.firstRun.task.lastRunStatus).toBe("running");
    expect(outcome.secondRun.task.lastRunStatus).toBe("running");
    // Emission 0: initial snapshot, Emission 1: immediate runNow task ("running"), Emission 2: follow-up list ("succeeded", new nextRunAt).
    expect(outcome.emissions).toHaveLength(3);
    expect(outcome.emissions[0]?.tasks[0]?.nextRunAt).toBe("2026-12-03T09:00:00.000Z");
    expect(outcome.emissions[1]?.tasks[0]?.lastRunStatus).toBe("running");
    expect(outcome.emissions[2]?.tasks[0]?.lastRunStatus).toBe("succeeded");
    expect(outcome.emissions[2]?.tasks[0]?.nextRunAt).toBe("2026-12-04T09:00:00.000Z");
    expect(outcome.listCalls).toBe(3);
  });

  it("polls for desktop-side changes, deduplicates identical snapshots, tolerates transient errors, and stops cleanly on teardown", async () => {
    let pollCount = 0;
    const host = makeHostDouble({
      command: (frame) => {
        if (frame.type === "list_scheduled_tasks") {
          pollCount += 1;
          // 1st call: initial snapshot
          // 2nd call: unchanged (must be deduplicated)
          // 3rd call: transient host failure (must not fail stream)
          // 4th+ call: desktop added a new routine (must emit)
          if (pollCount === 3) {
            return {
              type: "command_result",
              ok: false,
              error: {
                code: "unavailable",
                reason: "busy",
                message: "transient error",
                retryable: true,
              },
            };
          }
          const tasks = pollCount >= 4 ? [SAMPLE_VIEW, INTERVAL_VIEW] : [SAMPLE_VIEW];
          return { type: "command_result", ok: true, value: { scheduledTasks: tasks } };
        }
        return { type: "command_result", ok: true };
      },
    });

    const outcome = await run(
      Effect.scoped(
        Effect.gen(function* () {
          const wire = yield* makeGoat2Wire(host.socket);
          const emissions = Array.from(
            yield* Stream.runCollect(
              subscribeGoat2ScheduledTasks(wire, {}, { pollIntervalMs: 15 }).pipe(Stream.take(2)),
            ),
          );
          const countAfterTeardown = pollCount;
          // Wait multiple poll intervals after stream teardown to confirm polling fiber stopped.
          // discipline-allow: test-fixed-sleep lifted GOAT 1 test moved unchanged from packages/v1 (Stage 3 PR-4)
          yield* Effect.sleep("60 millis");
          return { emissions, countAfterTeardown, countAfterWait: pollCount };
        }),
      ),
    );

    expect(outcome.emissions).toHaveLength(2);
    expect(outcome.emissions[0]?.tasks).toHaveLength(1);
    expect(outcome.emissions[1]?.tasks).toHaveLength(2);
    expect(outcome.emissions[1]?.tasks[1]?.id).toBe("task-ci");
    expect(outcome.countAfterTeardown).toBeGreaterThanOrEqual(4);
    expect(outcome.countAfterWait).toBe(outcome.countAfterTeardown);
  });
});
