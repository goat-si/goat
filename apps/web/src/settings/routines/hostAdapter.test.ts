import { describe, expect, it, vi } from "vitest";
import type {
  CommandValue,
  ScheduledTaskRunResult,
  ScheduledTaskView,
} from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import type { HostStatus } from "../../host/hostStatus.ts";
import type { CommandBody, CommandResult } from "../../host/wire.ts";
import { createHostRoutinesStore, probeRoutinesHostAvailability } from "./hostAdapter.ts";

function makeRealisticHostStatus(): HostStatus {
  return {
    type: "host_status",
    subId: "sub-host-status-1",
    pressure: {
      level: "ok",
      since: "2026-12-01T00:00:00.000Z",
      reasons: [],
      loadPerCore: 0.4,
      eventLoopDelayMs: 1,
    },
    disk: {
      level: "ok",
      since: "2026-12-01T00:00:00.000Z",
      availableBytes: 120_000_000_000,
      totalBytes: 500_000_000_000,
    },
    admission: {
      running: 0,
      waiting: 0,
      waitingThreadIds: [],
      maxRuns: 4,
    },
    forge: true,
    phones: { max: 5 },
  };
}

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
  const watchHostStatus = vi.fn((cb: (status: HostStatus | null) => void) => {
    if (connection === "open") {
      cb(makeRealisticHostStatus());
    } else {
      cb(null);
    }
    return () => {};
  });
  const client = {
    getSnapshot: () => ({ connection }),
    watchHostStatus,
    command,
  } as unknown as HostClient;
  return { client, command, watchHostStatus };
}

describe("createHostRoutinesStore", () => {
  it("parses an app_event view and creates, lists, and deletes it through the host", async () => {
    let tasks: ScheduledTaskView[] = [];
    const { client, command } = makeClient(async (body) => {
      if (body.type === "create_scheduled_task") {
        const created = makeTaskView({
          scheduledTaskId: "task-app",
          title: body.title ?? "Repository events",
          prompt: body.prompt,
          schedule: body.schedule,
          notificationPolicy: body.notificationPolicy ?? "all_runs",
          nextRunAt: null,
        });
        tasks = [created];
        return { ok: true, value: { scheduledTask: created } };
      }
      if (body.type === "list_scheduled_tasks") return { ok: true, value: { scheduledTasks: tasks } };
      if (body.type === "delete_scheduled_task") {
        tasks = tasks.filter((task) => task.scheduledTaskId !== body.scheduledTaskId);
        return { ok: true, value: {} };
      }
      return { ok: false, error: { code: "invalid_request", reason: "invalid_request", message: "Unexpected test frame", retryable: false } };
    });
    const store = createHostRoutinesStore(client);
    const schedule = {
      type: "app_event" as const,
      provider: "github" as const,
      connectionId: "github-1",
      accountId: "account-1",
      eventType: "pull_request",
      config: { repositories: ["goat-si/goat"], transport: "push" as const },
      coalesceWindowSeconds: 10,
      sameConversation: true,
    };
    const created = await store.createRoutine({
      title: "Repository events",
      prompt: "Review the event",
      enabled: true,
      schedule,
      notificationPolicy: "all_runs",
    });
    expect(created).toMatchObject({ ok: true, routine: { id: "task-app", schedule } });

    const listed = await store.listRoutines();
    expect(listed).toMatchObject({ ok: true, routines: [{ id: "task-app", schedule }] });
    expect(await store.deleteRoutine("task-app")).toEqual({ ok: true });
    expect(await store.listRoutines()).toMatchObject({ ok: true, routines: [] });
    expect(command.mock.calls.map(([body]) => body.type)).toEqual([
      "create_scheduled_task", "list_scheduled_tasks", "delete_scheduled_task", "list_scheduled_tasks",
    ]);
  });

  it("reads a routine's start and end, and leaves them out when the host sends none", async () => {
    const window = { startsAt: "2027-01-18T00:00:00.000Z", expiresAt: "2027-01-19T00:00:00.000Z" };
    const { client } = makeClient(async () => ({
      ok: true, value: { scheduledTasks: [makeTaskView(window), makeTaskView({ scheduledTaskId: "open" })] },
    }));
    const listed = await createHostRoutinesStore(client).listRoutines();
    if (!listed.ok) throw new Error("the list was refused");
    expect(listed.routines[0]).toMatchObject(window);
    expect(listed.routines[1]).not.toHaveProperty("startsAt");
    expect(listed.routines[1]).not.toHaveProperty("expiresAt");
  });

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

  it("tests an edited gate script and waits as long as the script may run", async () => {
    const tested = { outcome: "skip", reason: "exit code 1", durationMs: 8 } as const;
    const { client, command } = makeClient(async () => ({ ok: true, value: { gateScriptTest: tested } }));
    const store = createHostRoutinesStore(client);
    const res = await store.testGateScript?.("task-1", { gateScript: "exit 1", gateTimeoutMs: 120_000 });
    expect(res).toEqual({ ok: true, routine: tested });
    expect(command).toHaveBeenCalledWith(
      { type: "test_gate_script", scheduledTaskId: "task-1", gateScript: "exit 1", gateTimeoutMs: 120_000 },
      undefined,
      { timeoutMs: 130_000 },
    );
    // A host that knows no such command answers an error, not a verdict.
    const old = makeClient(async () => ({ ok: false, error: { code: "invalid_request", reason: "invalid_frame", message: "unknown frame" } } as never));
    const refused = await createHostRoutinesStore(old.client).testGateScript?.("task-1", { gateScript: "exit 1", gateTimeoutMs: null });
    expect(refused).toMatchObject({ ok: false, message: "unknown frame" });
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

    const { client: internalErrClient, command: internalErrCmd } = makeClient(async () => ({
      ok: false,
      error: {
        code: "internal",
        reason: "db_locked",
        retryable: true,
        message: "Scheduler database temporarily busy",
      },
    }));
    expect(await createHostRoutinesStore(internalErrClient).listRoutines()).toEqual({
      ok: false,
      kind: "error",
      message: "Scheduler database temporarily busy",
    });
    expect(internalErrCmd).toHaveBeenCalledTimes(1);
    expect(internalErrCmd).toHaveBeenCalledWith({ type: "list_scheduled_tasks" });
  });

  it("works against a live HostFrame::HostStatus (no scheduledTasks/routines field) and calls list_scheduled_tasks once", async () => {
    const task = makeTaskView({ scheduledTaskId: "task-live-1", title: "Live morning brief" });
    const runResult: ScheduledTaskRunResult = {
      scheduledTaskId: "task-live-1",
      firingId: "fire-live-1",
      threadId: "thread-live-1",
      link: null,
      runId: "run-live-1",
      dispatchStatus: "dispatched",
      task: makeTaskView({ scheduledTaskId: "task-live-1", lastRunStatus: "running" }),
    };

    const { client, command, watchHostStatus } = makeClient(async (body) => {
      switch (body.type) {
        case "list_scheduled_tasks":
          return { ok: true, value: { scheduledTasks: [task] } };
        case "create_scheduled_task":
          return { ok: true, value: { scheduledTask: task } };
        case "update_scheduled_task":
          return { ok: true, value: { scheduledTask: makeTaskView({ scheduledTaskId: "task-live-1", enabled: false }) } };
        case "run_scheduled_task":
          return { ok: true, value: { scheduledTaskRun: runResult } };
        case "delete_scheduled_task":
          return { ok: true, value: { scheduledTaskDeleted: true } };
        default:
          return {
            ok: false,
            error: { code: "invalid_request", reason: "bad_frame", retryable: false, message: "unexpected" },
          };
      }
    });

    const store = createHostRoutinesStore(client);

    const listed = await store.listRoutines();
    expect(listed.ok).toBe(true);
    if (listed.ok) {
      expect(listed.routines.map((item) => item.id)).toEqual(["task-live-1"]);
    }
    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenNthCalledWith(1, { type: "list_scheduled_tasks" });

    const created = await store.createRoutine({
      title: "Live morning brief",
      prompt: "Summarize overnight activity",
      enabled: true,
      schedule: { type: "interval", everyMs: 600_000 },
      notificationPolicy: "important_updates",
    });
    expect(created.ok).toBe(true);
    expect(command).toHaveBeenCalledTimes(2);
    expect(command).toHaveBeenNthCalledWith(2, expect.objectContaining({ type: "create_scheduled_task" }));

    const toggled = await store.setRoutineEnabled("task-live-1", false);
    expect(toggled.ok).toBe(true);
    expect(command).toHaveBeenCalledTimes(3);
    expect(command).toHaveBeenNthCalledWith(3, {
      type: "update_scheduled_task",
      scheduledTaskId: "task-live-1",
      enabled: false,
    });

    const ran = await store.runRoutineNow("task-live-1");
    expect(ran.ok).toBe(true);
    expect(command).toHaveBeenCalledTimes(4);
    expect(command).toHaveBeenNthCalledWith(4, {
      type: "run_scheduled_task",
      scheduledTaskId: "task-live-1",
    });

    const deleted = await store.deleteRoutine("task-live-1");
    expect(deleted).toEqual({ ok: true });
    expect(command).toHaveBeenCalledTimes(5);
    expect(command).toHaveBeenNthCalledWith(5, {
      type: "delete_scheduled_task",
      scheduledTaskId: "task-live-1",
    });

    expect(watchHostStatus).not.toHaveBeenCalled();
  });
});

describe("createHostRoutinesStore bot ownership (boundThreadId)", () => {
  it("keeps each routine's bound thread so a bot can find its own routines", async () => {
    const value: CommandValue = {
      scheduledTasks: [
        makeTaskView({ scheduledTaskId: "bot-routine", boundThreadId: "t-reviewer", freshSession: false }),
        makeTaskView({ scheduledTaskId: "unbound", boundThreadId: null, freshSession: false }),
        makeTaskView({ scheduledTaskId: "blank", boundThreadId: "  ", freshSession: false }),
      ],
    };
    const { client } = makeClient(async () => ({ ok: true, value }));
    const res = await createHostRoutinesStore(client).listRoutines();
    if (!res.ok) throw new Error("expected routines");
    expect(res.routines.map((r) => [r.id, r.boundThreadId])).toEqual([
      ["bot-routine", "t-reviewer"],
      ["unbound", null],
      ["blank", null],
    ]);
  });

  it("sends boundThreadId on create_scheduled_task for a bot's routine and omits it for no bot", async () => {
    const created = makeTaskView({ scheduledTaskId: "task-bot", boundThreadId: "t-reviewer", freshSession: false });
    const { client, command } = makeClient(async () => ({ ok: true, value: { scheduledTask: created } }));
    const store = createHostRoutinesStore(client);
    const res = await store.createRoutine({
      title: "Morning brief",
      prompt: "Summarize overnight PRs",
      enabled: true,
      schedule: { type: "interval", everyMs: 3_600_000 },
      notificationPolicy: "important_updates",
      boundThreadId: "t-reviewer",
    });
    expect(command).toHaveBeenLastCalledWith({
      type: "create_scheduled_task",
      title: "Morning brief",
      prompt: "Summarize overnight PRs",
      enabled: true,
      schedule: { type: "interval", everyMs: 3_600_000 },
      notificationPolicy: "important_updates",
      boundThreadId: "t-reviewer",
    });
    expect(res).toMatchObject({ ok: true, routine: { id: "task-bot", boundThreadId: "t-reviewer" } });

    await store.createRoutine({
      title: "Nightly",
      prompt: "Run nightly",
      enabled: true,
      schedule: { type: "interval", everyMs: 3_600_000 },
      notificationPolicy: "all_runs",
      boundThreadId: null,
    });
    const sent = command.mock.calls.at(-1)?.[0] as Record<string, unknown>;
    expect(sent.type).toBe("create_scheduled_task");
    expect("boundThreadId" in sent).toBe(false);
    // The WS host refuses freshSession=true; a bot routine runs in the bot's own chat instead.
    expect("freshSession" in sent).toBe(false);
  });

  it("reassigns a routine with update_scheduled_task: a bot thread binds it, null unbinds it", async () => {
    const { client, command } = makeClient(async (body) => ({
      ok: true,
      value: {
        scheduledTask: makeTaskView({
          scheduledTaskId: "task-1",
          freshSession: false,
          boundThreadId: (body as { boundThreadId?: string | null }).boundThreadId ?? null,
          notificationPolicy: "all_runs",
        }),
      },
    }));
    const store = createHostRoutinesStore(client);
    const bound = await store.updateRoutine("task-1", { boundThreadId: "t-main" });
    expect(command).toHaveBeenLastCalledWith({
      type: "update_scheduled_task",
      scheduledTaskId: "task-1",
      boundThreadId: "t-main",
    });
    expect(bound).toMatchObject({ ok: true, routine: { id: "task-1", boundThreadId: "t-main" } });

    const unbound = await store.updateRoutine("task-1", { boundThreadId: null, notificationPolicy: "all_runs" });
    expect(command).toHaveBeenLastCalledWith({
      type: "update_scheduled_task",
      scheduledTaskId: "task-1",
      boundThreadId: null,
      notificationPolicy: "all_runs",
    });
    expect(unbound).toMatchObject({ ok: true, routine: { id: "task-1", boundThreadId: null } });
  });

  it("says why when the host refuses a reassignment", async () => {
    const { client } = makeClient(async () => ({
      ok: false,
      error: {
        code: "invalid_request",
        reason: "invalid_request",
        retryable: false,
        message: "boundThreadId belongs to a different project than the scheduled task",
      },
    }));
    const res = await createHostRoutinesStore(client).updateRoutine("task-1", { boundThreadId: "t-main" });
    expect(res).toEqual({
      ok: false,
      message: "boundThreadId belongs to a different project than the scheduled task",
      code: "invalid_request",
    });
  });
});

describe("probeRoutinesHostAvailability", () => {
  it("returns available against realistic HostFrame::HostStatus when list_scheduled_tasks succeeds", async () => {
    const { client, command, watchHostStatus } = makeClient(async () => ({
      ok: true,
      value: { scheduledTasks: [] },
    }));

    expect(await probeRoutinesHostAvailability(client)).toBe("available");
    expect(command).toHaveBeenCalledTimes(1);
    expect(command).toHaveBeenCalledWith({ type: "list_scheduled_tasks" });
    expect(watchHostStatus).not.toHaveBeenCalled();
  });

  it("returns disconnected for null, non-open, or not_connected responses", async () => {
    expect(await probeRoutinesHostAvailability(null)).toBe("disconnected");

    const { client: closedClient, command: closedCmd } = makeClient(async () => ({
      ok: true,
      value: { scheduledTasks: [] },
    }), "closed");
    expect(await probeRoutinesHostAvailability(closedClient)).toBe("disconnected");
    expect(closedCmd).not.toHaveBeenCalled();

    const { client: connectingClient } = makeClient(async () => ({
      ok: true,
      value: { scheduledTasks: [] },
    }), "connecting");
    expect(await probeRoutinesHostAvailability(connectingClient)).toBe("disconnected");

    const { client: notConnectedClient } = makeClient(async () => ({
      ok: false,
      error: {
        code: "internal",
        reason: "not_connected",
        retryable: true,
        message: "Host socket closed",
      },
    }));
    expect(await probeRoutinesHostAvailability(notConnectedClient)).toBe("disconnected");
  });

  it("returns unavailable for unsupported command errors, malformed payloads, and rejected promises", async () => {
    const unsupportedCases: Array<Omit<CommandResult, "type" | "reqId">> = [
      {
        ok: false,
        error: {
          code: "bad_frame" as unknown as NonNullable<CommandResult["error"]>["code"],
          reason: "bad_frame",
          retryable: false,
          message: "not a valid list_scheduled_tasks frame",
        },
      },
      {
        ok: false,
        error: {
          code: "invalid_request",
          reason: "unsupported_command",
          retryable: false,
          message: "unsupported command",
        },
      },
      {
        ok: false,
        error: {
          code: "invalid_request",
          reason: "not_available",
          retryable: false,
          message: "scheduled tasks are disabled",
        },
      },
      {
        ok: false,
        error: {
          code: "invalid_request",
          reason: "unimplemented",
          retryable: false,
          message: "unimplemented",
        },
      },
      {
        ok: false,
        error: {
          code: "invalid_request",
          reason: "parse_error",
          retryable: false,
          message: "unknown variant `list_scheduled_tasks`, expected one of ...",
        },
      },
      {
        ok: true,
        value: {},
      },
    ];

    for (const response of unsupportedCases) {
      const { client } = makeClient(async () => response);
      expect(await probeRoutinesHostAvailability(client)).toBe("unavailable");
    }

    const rejectingClient = {
      getSnapshot: () => ({ connection: "open" as const }),
      watchHostStatus: vi.fn((cb: (status: HostStatus | null) => void) => {
        cb(makeRealisticHostStatus());
        return () => {};
      }),
      command: vi.fn(async () => {
        throw new Error("transport exploded");
      }),
    } as unknown as HostClient;
    expect(await probeRoutinesHostAvailability(rejectingClient)).toBe("unavailable");

    let currentConnection: "open" | "closed" = "open";
    const disconnectRejectingClient = {
      getSnapshot: () => ({ connection: currentConnection }),
      command: vi.fn(async () => {
        currentConnection = "closed";
        throw new Error("socket closed mid-flight");
      }),
    } as unknown as HostClient;
    expect(await probeRoutinesHostAvailability(disconnectRejectingClient)).toBe("disconnected");
  });
});
