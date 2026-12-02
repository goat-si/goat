import { describe, expect, it, vi } from "vitest";
import type {
  CommandValue,
  ScheduledTaskRunResult,
  ScheduledTaskView,
} from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import { createHostRoutinesStore } from "./hostAdapter.ts";

function makeTaskView(overrides: Partial<ScheduledTaskView> = {}): ScheduledTaskView {
  return {
    routineMode: null,
    scheduledTaskId: "task-1",
    title: "Daily triage",
    prompt: "Check open pull requests",
    enabled: true,
    projectId: "proj-1",
    boundThreadId: null,
    freshSession: true,
    schedule: { type: "fixed_time", timeOfDay: "09:30", weekdays: [1, 2, 3, 4, 5] },
    notificationPolicy: "important_updates",
    nextRunAt: "2026-12-03T09:30:00.000Z",
    lastRunStatus: "succeeded",
    lastRun: {
      firingId: "fire-1",
      runId: "run-1",
      threadId: "thread-9",
      status: "succeeded",
      dispatchStatus: "dispatched",
      requestedAt: "2026-12-02T09:30:00.000Z",
      dispatchedAt: "2026-12-02T09:30:01.000Z",
      completedAt: "2026-12-02T09:31:00.000Z",
      error: null,
    },
    recentRuns: [],
    recentRunsIncomplete: false,
    lastRunError: null,
    runCount: 4,
    lastRunAt: "2026-12-02T09:31:00.000Z",
    webhookUrl: null,
    webhookUrlUnavailableReason: null,
    webhookSignature: null,
    webhookSignatureSecretRef: null,
    ...overrides,
  };
}

function makeClient(
  commandImpl: (body: CommandBody) => Promise<Omit<CommandResult, "type" | "reqId">>,
  connection: "open" | "closed" | "connecting" = "open",
) {
  const command = vi.fn(async (body: CommandBody): Promise<CommandResult> => {
    const partial = await commandImpl(body);
    return { type: "command_result", reqId: "req-1", ...partial };
  });
  const client = {
    getSnapshot: () => ({ connection }),
    command,
  } as unknown as HostClient;
  return { client, command };
}

describe("createHostRoutinesStore", () => {
  it("lists routines from CommandValue.scheduledTasks including webhook metadata", async () => {
    const fixedTask = makeTaskView();
    const webhookTask = makeTaskView({
      scheduledTaskId: "task-hook",
      title: "CI webhook",
      prompt: "Summarize failing workflow",
      enabled: false,
      schedule: {
        type: "webhook",
        signature: { header: "X-Hub-Signature-256", secretSet: true },
      },
      notificationPolicy: "failed_runs_only",
      nextRunAt: null,
      lastRunStatus: "failed",
      lastRun: {
        firingId: "fire-2",
        runId: null,
        threadId: "thread-hook",
        status: "failed",
        dispatchStatus: "failed",
        requestedAt: "2026-12-02T08:00:00.000Z",
        dispatchedAt: null,
        completedAt: null,
        error: "Signature mismatch",
      },
      lastRunError: null,
      lastRunAt: null,
      runCount: 1,
      webhookUrl: "https://hooks.example.test/task-hook",
      webhookUrlUnavailableReason: null,
      webhookSignature: "set",
      webhookSignatureSecretRef: "sec-1",
    });

    const value: CommandValue = { scheduledTasks: [fixedTask, webhookTask] };
    const { client, command } = makeClient(async () => ({ ok: true, value }));
    const store = createHostRoutinesStore(client);

    const res = await store.listRoutines();
    expect(command).toHaveBeenCalledWith({ type: "list_scheduled_tasks" });
    expect(res.ok).toBe(true);
    if (!res.ok) return;
    expect(res.routines).toHaveLength(2);
    expect(res.routines[0]).toMatchObject({
      id: "task-1",
      title: "Daily triage",
      prompt: "Check open pull requests",
      enabled: true,
      schedule: { type: "fixed_time", timeOfDay: "09:30", weekdays: [1, 2, 3, 4, 5] },
      nextRunAt: "2026-12-03T09:30:00.000Z",
      lastRunAt: "2026-12-02T09:31:00.000Z",
      lastRunStatus: "succeeded",
      lastRunError: null,
      lastRunThreadId: "thread-9",
      runCount: 4,
      notificationPolicy: "important_updates",
    });
    expect(res.routines[1]).toMatchObject({
      id: "task-hook",
      enabled: false,
      schedule: {
        type: "webhook",
        signatureSet: true,
        signatureHeader: "X-Hub-Signature-256",
        webhookUrl: "https://hooks.example.test/task-hook",
      },
      lastRunStatus: "failed",
      lastRunAt: "2026-12-02T08:00:00.000Z",
      lastRunError: "Signature mismatch",
      lastRunThreadId: "thread-hook",
      runCount: 1,
      notificationPolicy: "failed_runs_only",
    });
  });

  it("maps webhook unavailable reason when webhookUrl is absent", async () => {
    const unavailableHook = makeTaskView({
      scheduledTaskId: "task-hook-off",
      schedule: { type: "webhook" },
      webhookUrl: null,
      webhookUrlUnavailableReason: "Remote relay is disabled",
      webhookSignature: "none",
    });
    const value: CommandValue = { scheduledTasks: [unavailableHook] };
    const { client } = makeClient(async () => ({ ok: true, value }));
    const res = await createHostRoutinesStore(client).listRoutines();
    expect(res.ok).toBe(true);
    if (!res.ok) return;
    expect(res.routines[0]?.schedule).toEqual({
      type: "webhook",
      signatureSet: false,
      webhookUrlUnavailableReason: "Remote relay is disabled",
    });
  });

  it("creates a routine with wire-clean schedule payload and reads CommandValue.scheduledTask", async () => {
    const created = makeTaskView({
      scheduledTaskId: "task-new",
      title: "Webhook sync",
      prompt: "Run sync",
      schedule: { type: "webhook" },
      webhookUrl: "https://hooks.example.test/task-new",
      webhookSignature: "none",
    });
    const value: CommandValue = { scheduledTask: created };
    const { client, command } = makeClient(async () => ({ ok: true, value }));
    const store = createHostRoutinesStore(client);

    const res = await store.createRoutine({
      title: "Webhook sync",
      prompt: "Run sync",
      enabled: true,
      schedule: {
        type: "webhook",
        signatureSet: false,
        signatureHeader: "X-Hub-Signature-256",
        webhookUrl: "https://ignored.local",
        webhookUrlUnavailableReason: null,
      },
      notificationPolicy: "all_runs",
    });

    expect(command).toHaveBeenCalledWith({
      type: "create_scheduled_task",
      title: "Webhook sync",
      prompt: "Run sync",
      enabled: true,
      schedule: {
        type: "webhook",
        signature: {
          header: "X-Hub-Signature-256",
          secretSet: false,
        },
      },
      notificationPolicy: "all_runs",
    });
    expect(res).toMatchObject({
      ok: true,
      routine: {
        id: "task-new",
        title: "Webhook sync",
        schedule: {
          type: "webhook",
          signatureSet: false,
          webhookUrl: "https://hooks.example.test/task-new",
        },
      },
    });
  });

  it("omits null weekdays when creating fixed_time routines", async () => {
    const created = makeTaskView({
      scheduledTaskId: "task-daily",
      schedule: { type: "fixed_time", timeOfDay: "08:00" },
    });
    const { client, command } = makeClient(async () => ({
      ok: true,
      value: { scheduledTask: created },
    }));
    await createHostRoutinesStore(client).createRoutine({
      title: "Daily",
      prompt: "Go",
      enabled: true,
      schedule: { type: "fixed_time", timeOfDay: "08:00", weekdays: null },
      notificationPolicy: "important_updates",
    });
    expect(command).toHaveBeenCalledWith({
      type: "create_scheduled_task",
      title: "Daily",
      prompt: "Go",
      enabled: true,
      schedule: { type: "fixed_time", timeOfDay: "08:00" },
      notificationPolicy: "important_updates",
    });
  });

  it("toggles routine enabled state via update_scheduled_task and scheduledTaskId", async () => {
    const updated = makeTaskView({ scheduledTaskId: "task-1", enabled: false });
    const value: CommandValue = { scheduledTask: updated };
    const { client, command } = makeClient(async () => ({ ok: true, value }));
    const res = await createHostRoutinesStore(client).setRoutineEnabled("task-1", false);

    expect(command).toHaveBeenCalledWith({
      type: "update_scheduled_task",
      scheduledTaskId: "task-1",
      enabled: false,
    });
    expect(res).toMatchObject({ ok: true, routine: { id: "task-1", enabled: false } });
  });

  it("runs routine now via run_scheduled_task and extracts scheduledTaskRun.task", async () => {
    const updatedTask = makeTaskView({
      scheduledTaskId: "task-1",
      lastRunStatus: "running",
      lastRun: null,
      runCount: 5,
    });
    const runResult: ScheduledTaskRunResult = {
      scheduledTaskId: "task-1",
      firingId: "fire-5",
      threadId: "thread-live-5",
      link: null,
      runId: "run-5",
      dispatchStatus: "dispatched",
      task: updatedTask,
    };
    const value: CommandValue = { scheduledTaskRun: runResult };
    const { client, command } = makeClient(async () => ({ ok: true, value }));
    const res = await createHostRoutinesStore(client).runRoutineNow("task-1");

    expect(command).toHaveBeenCalledWith({
      type: "run_scheduled_task",
      scheduledTaskId: "task-1",
    });
    expect(res).toMatchObject({
      ok: true,
      routine: {
        id: "task-1",
        lastRunStatus: "running",
        lastRunThreadId: "thread-live-5",
        runCount: 5,
      },
    });
  });

  it("deletes routine via delete_scheduled_task with scheduledTaskId", async () => {
    const value: CommandValue = { scheduledTaskDeleted: true };
    const { client, command } = makeClient(async () => ({ ok: true, value }));
    const res = await createHostRoutinesStore(client).deleteRoutine("task-1");

    expect(command).toHaveBeenCalledWith({
      type: "delete_scheduled_task",
      scheduledTaskId: "task-1",
    });
    expect(res).toEqual({ ok: true });
  });

  it("surfaces disconnected, unsupported, and host error states honestly", async () => {
    const nullStore = createHostRoutinesStore(null);
    expect(await nullStore.listRoutines()).toEqual({ ok: false, kind: "disconnected" });
    expect(await nullStore.deleteRoutine("task-1")).toMatchObject({ ok: false, code: "unavailable" });

    const { client: closedClient } = makeClient(async () => ({ ok: true }), "closed");
    const closedStore = createHostRoutinesStore(closedClient);
    expect(await closedStore.listRoutines()).toEqual({ ok: false, kind: "disconnected" });
    expect(await closedStore.runRoutineNow("task-1")).toMatchObject({ ok: false, code: "unavailable" });

    const { client: unsupportedClient } = makeClient(async () => ({
      ok: false,
      error: {
        code: "invalid_request",
        reason: "bad_frame",
        retryable: false,
        message: "unknown command list_scheduled_tasks",
      },
    }));
    const unsupportedStore = createHostRoutinesStore(unsupportedClient);
    expect(await unsupportedStore.listRoutines()).toEqual({
      ok: false,
      kind: "unavailable",
      message: "unknown command list_scheduled_tasks",
    });
    expect(await unsupportedStore.setRoutineEnabled("task-1", true)).toEqual({
      ok: false,
      message: "unknown command list_scheduled_tasks",
      code: "unavailable",
    });

    const { client: notFoundClient } = makeClient(async () => ({
      ok: false,
      error: {
        code: "not_found",
        reason: "scheduled_task_not_found",
        retryable: false,
        message: "Routine not found",
      },
    }));
    expect(await createHostRoutinesStore(notFoundClient).deleteRoutine("missing")).toEqual({
      ok: false,
      message: "Routine not found",
      code: "not_found",
    });

    const { client: malformedClient } = makeClient(async () => ({
      ok: true,
      value: {},
    }));
    expect(await createHostRoutinesStore(malformedClient).listRoutines()).toEqual({
      ok: false,
      kind: "unavailable",
    });
  });
});
