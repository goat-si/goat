import { WsRpcGroup, WS_METHODS } from "./rpc.ts";
import { MemoryCurrentAccess, MemoryTaskGrantCeilingField } from "./memory.ts";
import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";

import {
  ForwardCompatibleArray,
  ForwardCompatibleOptional,
  IsoDateTime,
  ProjectId,
  ScheduledTaskId,
  ThreadId,
  TrimmedNonEmptyString,
} from "./baseSchemas.ts";
import { ModelSelection } from "./modelSelection.ts";
import {
  OrchestrationV2Actor,
  OrchestrationV2CreationSource,
  OrchestrationV2ThreadLaunchWorkspaceStrategy,
} from "./orchestrationV2.ts";
import { ProviderInteractionMode, RuntimeMode } from "./providerPolicy.ts";
import {
  MIN_SCHEDULED_TASK_INTERVAL_MS,
  ScheduledTask,
  ScheduledTaskListResult,
  ScheduledTaskRun,
  ScheduledTaskRunStatus,
  ScheduledTaskUpsertInput,
  ScheduledTaskSchedule,
  ScheduledTaskUpsertSchedule,
  ScheduledTaskWebhookEndpoint,
  ScheduledTaskReplayWebhookDeliveryInput,
  ScheduledTaskTestWebhookInput,
  ScheduledTaskWebhookDeliveryOutcome,
  ScheduledTaskWebhookQueuedDeliveryResult,
  WEBHOOK_TEST_BODY_MAX_LENGTH,
} from "./scheduledTask.ts";

import { ScheduledTaskRecentRun } from "./scheduledTaskRecentRuns.ts";

// ScheduledTask as clients shipped before recentRuns decode it, frozen at f74894c1a2e.
const ShippedScheduledTask = Schema.Struct({
  memoryGrantCeiling: MemoryTaskGrantCeilingField,
  currentMemoryAccess: Schema.optionalKey(MemoryCurrentAccess),
  id: ScheduledTaskId,
  title: TrimmedNonEmptyString,
  prompt: TrimmedNonEmptyString,
  enabled: Schema.Boolean,
  notificationPolicy: Schema.optional(Schema.String),
  schedule: ScheduledTaskSchedule,
  projectId: ProjectId,
  threadId: Schema.NullOr(ThreadId),
  workspaceStrategy: OrchestrationV2ThreadLaunchWorkspaceStrategy,
  modelSelection: ModelSelection,
  runtimeMode: RuntimeMode,
  interactionMode: ProviderInteractionMode,
  createdBy: OrchestrationV2Actor,
  creationSource: OrchestrationV2CreationSource,
  createdAt: IsoDateTime,
  updatedAt: IsoDateTime,
  nextRunAt: Schema.NullOr(IsoDateTime),
  lastRunAt: Schema.NullOr(IsoDateTime),
  lastRunStatus: ScheduledTaskRunStatus,
  lastRun: ForwardCompatibleOptional(ScheduledTaskRun),
  lastRunError: Schema.NullOr(Schema.String),
  runCount: Schema.Int.check(Schema.isGreaterThanOrEqualTo(0)),
  webhook: Schema.optional(ScheduledTaskWebhookEndpoint),
  goatBotRoutine: Schema.optionalKey(Schema.Literal(true)),
});
const decodeShippedList = Schema.decodeUnknownSync(
  Schema.fromJsonString(
    Schema.Struct({
      tasks: ForwardCompatibleArray(ShippedScheduledTask),
      timeZone: Schema.optional(TrimmedNonEmptyString),
    }),
  ),
);

const decodeSchedule = Schema.decodeUnknownSync(ScheduledTaskSchedule);
const decodeUpsertSchedule = Schema.decodeUnknownSync(ScheduledTaskUpsertSchedule);

describe("ScheduledTaskSchedule", () => {
  it("keeps legacy sub-minute persisted schedules readable", () => {
    expect(
      decodeSchedule({
        type: "interval",
        everyMs: MIN_SCHEDULED_TASK_INTERVAL_MS - 1,
      }),
    ).toEqual({
      type: "interval",
      everyMs: MIN_SCHEDULED_TASK_INTERVAL_MS - 1,
    });
  });
});

it.each(["literal", " ", "\t\n", "{{body.bad", "{{unknown.field}}"])(
  "rejects invalid dedupe template %s",
  (replayKey) => {
    expect(() => decodeUpsertSchedule({ type: "webhook", dedupe: { replayKey } })).toThrow();
    expect(() =>
      decodeUpsertSchedule({ type: "webhook", dedupe: { coalesceKey: replayKey } }),
    ).toThrow();
  },
);
describe("webhook filters", () => {
  const accepts = (filters: unknown) => {
    try {
      decodeUpsertSchedule({ type: "webhook", filters });
      return true;
    } catch {
      return false;
    }
  };

  it("rejects empty or unknown paths, unknown ops, and values that do not fit the op", () => {
    expect(accepts([{ path: "", op: "exists" }])).toBe(false);
    expect(accepts([{ path: "  ", op: "exists" }])).toBe(false);
    expect(accepts([{ path: "request", op: "exists" }])).toBe(false);
    expect(accepts([{ path: "header.x-github-event", op: "exists" }])).toBe(false);
    expect(accepts([{ path: "body.action", op: "in", value: "opened" }])).toBe(false);
    expect(accepts([{ path: "body.action", op: "in", value: [] }])).toBe(false);
    for (const value of ["", " opened", "opened ", "a,b"]) {
      expect(accepts([{ path: "body.action", op: "in", value: [value] }])).toBe(false);
    }
    expect(accepts([{ path: "body.label.name", op: "in", value: ["needs review"] }])).toBe(true);
    expect(accepts([{ path: "body.action", op: "equals" }])).toBe(false);
    expect(accepts([{ path: "body.action", op: "matches", value: "^opened$" }])).toBe(false);
  });
});

describe("persisted task memory ceiling", () => {
  it("omits default ceilings from JSON and preserves explicit access ceilings", () => {
    const row = {
      id: "task",
      title: "Synthetic schedule",
      prompt: "Synthetic prompt",
      enabled: true,
      schedule: { type: "interval", everyMs: 60000 },
      projectId: "project",
      threadId: null,
      workspaceStrategy: { type: "root" },
      modelSelection: { instanceId: "codex", model: "model" },
      runtimeMode: "full-access",
      interactionMode: "default",
      createdBy: "agent",
      creationSource: "mcp",
      createdAt: "2026-10-15T00:00:00.000Z",
      updatedAt: "2026-10-15T00:00:00.000Z",
      nextRunAt: null,
      lastRunAt: null,
      lastRunStatus: "never",
      lastRunError: null,
      runCount: 0,
    };
    const persisted = Schema.decodeUnknownSync(ScheduledTask)(row);
    expect(persisted.memoryGrantCeiling).toBe("none");
    expect(persisted).not.toHaveProperty("currentMemoryAccess");
    const assessment = { access: "read", reason: "read_only_destination" } as const;
    const current = Schema.decodeUnknownSync(ScheduledTask)({
      ...row,
      currentMemoryAccess: assessment,
    });
    expect(
      Schema.decodeSync(Schema.fromJsonString(ScheduledTask))(
        Schema.encodeSync(Schema.fromJsonString(ScheduledTask))(current),
      ).currentMemoryAccess,
    ).toEqual(assessment);
    expect(() =>
      Schema.decodeUnknownSync(ScheduledTask)({
        ...row,
        currentMemoryAccess: { access: "write", reason: "ceiling" },
      }),
    ).toThrow();
    expect(() =>
      Schema.decodeUnknownSync(ScheduledTask)({
        ...row,
        currentMemoryAccess: { access: "none", reason: "/private/path" },
      }),
    ).toThrow();
    expect(
      Schema.decodeSync(Schema.fromJsonString(ScheduledTask))(
        Schema.encodeSync(Schema.fromJsonString(ScheduledTask))(persisted),
      ).memoryGrantCeiling,
    ).toBe("none");
    expect(() =>
      Schema.decodeSync(ScheduledTaskUpsertInput)({
        ...row,
        memoryGrantCeiling: "read_write",
      }),
    ).toThrow();
    const codec = Schema.Struct({ memoryGrantCeiling: MemoryTaskGrantCeilingField });
    expect(Schema.decodeSync(codec)({})).toEqual({ memoryGrantCeiling: "none" });
    expect(Schema.encodeSync(codec)({})).toEqual({});
    expect(
      JSON.parse(Schema.encodeSync(Schema.fromJsonString(ScheduledTask))(persisted)),
    ).not.toHaveProperty("memoryGrantCeiling");
    for (const memoryGrantCeiling of ["none", "read", "read_write"] as const) {
      expect(Schema.decodeSync(codec)({ memoryGrantCeiling })).toEqual({
        memoryGrantCeiling,
      });
      expect(Schema.encodeSync(codec)({ memoryGrantCeiling })).toEqual(
        memoryGrantCeiling === "none" ? {} : { memoryGrantCeiling },
      );
      const json = Schema.fromJsonString(ScheduledTask);
      const task = Schema.decodeUnknownSync(ScheduledTask)({ ...row, memoryGrantCeiling });
      const encoded = Schema.encodeSync(json)(task);
      if (memoryGrantCeiling === "none") {
        expect(JSON.parse(encoded)).not.toHaveProperty("memoryGrantCeiling");
      } else {
        expect(JSON.parse(encoded)).toHaveProperty("memoryGrantCeiling", memoryGrantCeiling);
      }
      expect(Schema.decodeSync(json)(encoded).memoryGrantCeiling).toBe(memoryGrantCeiling);
    }
    const rpc = WsRpcGroup.requests.get(WS_METHODS.scheduledTasksUpsert)!;
    const decodeRpc = Schema.decodeUnknownSync(Schema.fromJsonString(rpc.payloadSchema));
    const publicInput = {
      title: row.title,
      prompt: row.prompt,
      enabled: true,
      schedule: row.schedule,
      projectId: row.projectId,
      workspaceStrategy: row.workspaceStrategy,
      modelSelection: row.modelSelection,
      runtimeMode: row.runtimeMode,
      interactionMode: row.interactionMode,
    };
    expect(decodeRpc(JSON.stringify(publicInput))).toHaveProperty("title", row.title);
    for (const memoryGrantCeiling of ["none", "read", "read_write"])
      expect(() => decodeRpc(JSON.stringify({ ...publicInput, memoryGrantCeiling }))).toThrow();
    expect(() => Schema.decodeUnknownSync(codec)({ memoryGrantCeiling: "full-access" })).toThrow();
  });
});

describe("scheduled run outcomes", () => {
  const task = {
    id: "task",
    title: "Synthetic schedule",
    prompt: "Synthetic prompt",
    enabled: true,
    schedule: { type: "interval", everyMs: 60000 },
    projectId: "project",
    threadId: null,
    workspaceStrategy: { type: "root" },
    modelSelection: { instanceId: "codex", model: "model" },
    runtimeMode: "full-access",
    interactionMode: "default",
    createdBy: "user",
    creationSource: "web",
    createdAt: "2026-10-15T00:00:00.000Z",
    updatedAt: "2026-10-15T00:00:00.000Z",
    nextRunAt: null,
    lastRunAt: null,
    lastRunStatus: "running",
    lastRunError: null,
    runCount: 1,
  };
  const codec = Schema.fromJsonString(ScheduledTask);
  it("accepts a legacy task without lastRun", () => {
    expect(Schema.decodeUnknownSync(ScheduledTask)(task)).not.toHaveProperty("lastRun");
  });
  it.each([
    "dispatching",
    "queued",
    "running",
    "completed",
    "failed",
    "interrupted",
    "cancelled",
    "rolled_back",
    "unknown",
  ])("round-trips scheduled outcome %s through task JSON", (status) => {
    const lastRun = {
      firingId: "firing",
      dispatchStatus: "accepted",
      status,
      threadId: "thread",
      runId: "run",
      requestedAt: task.createdAt,
      dispatchedAt: task.createdAt,
      startedAt: null,
      completedAt: null,
    };
    const decoded = Schema.decodeUnknownSync(ScheduledTask)({ ...task, lastRun });
    const old = ScheduledTask.mapFields(({ lastRun: _lastRun, ...fields }) => fields);
    expect(
      Schema.decodeUnknownSync(Schema.fromJsonString(old))(Schema.encodeSync(codec)(decoded))
        .lastRunStatus,
    ).toBe("running");
    expect(Schema.decodeUnknownSync(codec)(Schema.encodeSync(codec)(decoded)).lastRun).toEqual(
      lastRun,
    );
  });
  it("keeps a task when a future nested outcome is unknown", () => {
    expect(
      Schema.decodeUnknownSync(ScheduledTask)({ ...task, lastRun: { status: "future" } }).lastRun,
    ).toBeUndefined();
  });
  it("ignores client-supplied lastRun on task mutation", () => {
    const input = Schema.decodeUnknownSync(ScheduledTaskUpsertInput)({
      ...task,
      lastRun: { status: "completed" },
      firingId: "forged",
    });
    expect(input).not.toHaveProperty("lastRun");
    expect(input).not.toHaveProperty("firingId");
  });
  it("old schema decodes new-server output", () => {
    const old = ScheduledTask.mapFields(({ lastRun: _lastRun, ...fields }) => fields);
    const output = Schema.decodeUnknownSync(ScheduledTask)(task);
    expect(
      Schema.decodeUnknownSync(Schema.fromJsonString(old))(Schema.encodeSync(codec)(output))
        .lastRunStatus,
    ).toBe("running");
  });

  const run = (index: number, overrides: Record<string, unknown> = {}) => ({
    firingId: `scheduled-task:goat-bot-check-in:thread:${index}:manual`,
    status: "completed",
    requestedAt: task.createdAt,
    completedAt: task.updatedAt,
    ...overrides,
  });
  const routine = {
    ...task,
    goatBotRoutine: true,
    recentRuns: [
      run(2, { quiet: true, conversation: { threadId: "bot-thread", inputId: "input-2" } }),
      run(1, { status: "failed", dispatchFailed: true }),
    ],
  };
  const decodeList = Schema.decodeUnknownSync(Schema.fromJsonString(ScheduledTaskListResult));
  it("a routine's recent runs decode, and older clients ignore them", () => {
    const wire = JSON.stringify({ tasks: [routine], timeZone: "Asia/Seoul" });
    const [decoded] = decodeList(wire).tasks;
    expect(decoded?.recentRuns).toEqual(routine.recentRuns);
    const { recentRuns: _recent, ...shipped } = decoded ?? {};
    expect(decodeShippedList(wire).tasks).toEqual([shipped]);
  });
  it("preserves base run fields across versions with and without provenance", () => {
    const baseRun = ScheduledTaskRecentRun.mapFields(
      ({ origin: _origin, taskThreadId: _taskThreadId, ...fields }) => fields,
    );
    const oldRun = routine.recentRuns[0];
    const newRun = { ...oldRun, origin: "event", taskThreadId: "work" };

    expect(Schema.decodeUnknownSync(baseRun)(newRun)).toEqual(oldRun);
    expect(Schema.decodeUnknownSync(ScheduledTaskRecentRun)(oldRun)).toEqual(oldRun);
    expect(
      decodeList(
        JSON.stringify({
          tasks: [{ ...routine, recentRuns: [newRun], recentRunsIncomplete: true }],
        }),
      ).tasks[0],
    ).toMatchObject({ recentRuns: [newRun], recentRunsIncomplete: true });
  });
  it("a recentRuns that is not an array drops the history and keeps the routine", () => {
    const [decoded] = decodeList(
      JSON.stringify({ tasks: [{ ...routine, recentRuns: { firingId: "firing" } }] }),
    ).tasks;
    expect(decoded).toHaveProperty("id", "task");
    expect(decoded).not.toHaveProperty("recentRuns");
  });
  it("keeps every readable run: more than seven, and a status added later", () => {
    const runs = Array.from({ length: 9 }, (_, index) => run(index));
    const future = run(9, { status: "paused_by_policy" });
    const [decoded] = decodeList(
      JSON.stringify({
        tasks: [
          {
            ...routine,
            recentRuns: [future, { status: 1 }, { ...run(10), dispatchFailed: false }, ...runs],
          },
        ],
      }),
    ).tasks;
    expect(decoded?.recentRuns).toEqual([future, ...runs]);
  });
});

it("accepts only known policy writes and keeps future policies on task reads", () => {
  const base = {
    title: "Task",
    prompt: "Run",
    enabled: true,
    schedule: { type: "interval", everyMs: 60000 },
    projectId: "project",
    workspaceStrategy: { type: "root" },
    modelSelection: { instanceId: "codex", model: "model" },
    runtimeMode: "full-access",
    interactionMode: "default",
  };
  const decode = Schema.decodeUnknownSync(ScheduledTaskUpsertInput);
  for (const notificationPolicy of ["all_runs", "failed_runs_only", "important_updates"])
    expect(decode({ ...base, notificationPolicy })).toHaveProperty(
      "notificationPolicy",
      notificationPolicy,
    );
  for (const notificationPolicy of [null, "future"])
    expect(() => decode({ ...base, notificationPolicy })).toThrow();
  expect(Schema.decodeUnknownSync(ScheduledTask.fields.notificationPolicy)("future")).toBe(
    "future",
  );
});

describe("mcp_event schedules", () => {
  const accepted = {
    type: "mcp_event",
    server: " github.tools:prod ",
    eventKind: "resources_updated",
    filter: {
      method: " notifications/resources/updated ",
      uriPrefix: "goat://files/",
      payload: [
        { path: "state", op: "equals", value: "crashed" },
        { path: "attempt", op: "notEquals", value: 3 },
        { path: "nested.name", op: "startsWith", value: "build-" },
        { path: "items[].id", op: "in", value: ["a", 2, true] },
        { path: "flag", op: "exists", value: false },
      ],
    },
  };

  it("accepts a server, event kind, and payload predicates on upsert", () => {
    expect(decodeUpsertSchedule(accepted)).toMatchObject({
      type: "mcp_event",
      server: "github.tools:prod",
      eventKind: "resources_updated",
    });
    expect(decodeUpsertSchedule({ type: "mcp_event", server: "github", eventKind: "notification" })).toEqual({
      type: "mcp_event",
      server: "github",
      eventKind: "notification",
    });
  });

  it("accepts filter null on upsert to clear the stored filter", () => {
    expect(decodeUpsertSchedule({ type: "mcp_event", server: "github", eventKind: "notification", filter: null })).toEqual({
      type: "mcp_event",
      server: "github",
      eventKind: "notification",
      filter: null,
    });
  });

  it("stays out of the app task schedule until the routine screens can show it", () => {
    expect(() => decodeSchedule(accepted)).toThrow();
  });

  it("rejects a bad server, unknown kind, and payload predicates that do not fit", () => {
    const rejects = (schedule: unknown) => {
      expect(() => decodeUpsertSchedule(schedule)).toThrow();
    };
    rejects({ type: "mcp_event", eventKind: "notification" });
    rejects({ type: "mcp_event", server: "a..b", eventKind: "notification" });
    rejects({ type: "mcp_event", server: ".", eventKind: "notification" });
    rejects({ type: "mcp_event", server: "with space", eventKind: "notification" });
    rejects({ type: "mcp_event", server: "s".repeat(129), eventKind: "notification" });
    rejects({ type: "mcp_event", server: "github", eventKind: "nope" });
    rejects({
      type: "mcp_event",
      server: "github",
      eventKind: "notification",
      filter: { method: " " },
    });
    rejects({
      type: "mcp_event",
      server: "github",
      eventKind: "notification",
      filter: { payload: [{ path: "a..b", op: "exists" }] },
    });
    rejects({
      type: "mcp_event",
      server: "github",
      eventKind: "notification",
      filter: { payload: [{ path: "state", op: "in", value: [null] }] },
    });
    rejects({
      type: "mcp_event",
      server: "github",
      eventKind: "notification",
      filter: { payload: [{ path: "state", op: "equals", value: null }] },
    });
    rejects({
      type: "mcp_event",
      server: "github",
      eventKind: "notification",
      filter: {
        payload: Array.from({ length: 17 }, (_, index) => ({ path: `k${index}`, op: "exists" })),
      },
    });
  });
});

describe("thread_event schedules", () => {
  const accepted = {
    type: "thread_event",
    eventKind: "thread.completed",
    filter: { payload: [{ path: "outcome", op: "equals", value: "completed" }] },
  };

  it("accepts every thread event kind on upsert and clears the filter with null", () => {
    for (const eventKind of [
      "thread.completed",
      "thread.needs_input",
      "thread.failed",
      "approval.requested",
      "pr.updated",
    ]) {
      expect(decodeUpsertSchedule({ type: "thread_event", eventKind })).toEqual({
        type: "thread_event",
        eventKind,
      });
    }
    expect(decodeUpsertSchedule(accepted)).toEqual(accepted);
    expect(decodeUpsertSchedule({ ...accepted, filter: null })).toMatchObject({ filter: null });
  });

  it("rejects unknown kinds, MCP-only fields and oversized filters", () => {
    for (const bad of [
      { type: "thread_event", eventKind: "notification" },
      { type: "thread_event" },
      {
        type: "thread_event",
        eventKind: "pr.updated",
        filter: { payload: Array.from({ length: 17 }, (_, i) => ({ path: "k" + i, op: "exists" })) },
      },
    ]) {
      expect(() => decodeUpsertSchedule(bad)).toThrow();
    }
  });

  it("stays out of the app task schedule until the routine screens can show it", () => {
    expect(() => decodeSchedule(accepted)).toThrow();
  });
});

describe("webhook auth, capture, and queued deliveries", () => {
  const task = {
    id: "task",
    title: "Hook",
    prompt: "Run",
    enabled: true,
    schedule: {
      type: "webhook",
      signature: { header: "x-signature", encoding: "hex", prefix: "", scheme: "later" },
    },
    projectId: "project",
    threadId: null,
    workspaceStrategy: { type: "root" },
    modelSelection: { instanceId: "codex", model: "model" },
    runtimeMode: "full-access",
    interactionMode: "default",
    createdBy: "user",
    creationSource: "web",
    createdAt: "2026-10-15T00:00:00.000Z",
    updatedAt: "2026-10-15T00:00:00.000Z",
    nextRunAt: null,
    lastRunAt: null,
    lastRunStatus: "never",
    lastRunError: null,
    runCount: 0,
    webhookAuth: "later",
    webhookPath: "/v1/hooks/task/token",
    captureMode: true,
  };

  it("keeps an unknown scheme and auth on a task read", () => {
    const decoded = Schema.decodeUnknownSync(ScheduledTask)(task);
    expect(decoded.webhookAuth).toBe("later");
    expect(decoded.webhookPath).toBe("/v1/hooks/task/token");
    expect(decoded.captureMode).toBe(true);
    expect(decoded.schedule).toMatchObject({
      type: "webhook",
      signature: { scheme: "later" },
    });
  });

  it("accepts a signed capture write and rejects an unknown scheme", () => {
    const decode = Schema.decodeUnknownSync(ScheduledTaskUpsertSchedule);
    expect(
      decode({
        type: "webhook",
        captureMode: true,
        signature: {
          header: "x-hub-signature-256",
          encoding: "hex",
          prefix: "sha256=",
          scheme: "github",
          secret: "topsecret",
        },
      }),
    ).toMatchObject({
      type: "webhook",
      captureMode: true,
      signature: { scheme: "github" },
    });
    expect(() =>
      decode({
        type: "webhook",
        signature: { header: "x-signature", encoding: "hex", prefix: "", scheme: "url_token" },
      }),
    ).toThrow();
  });

  it("names captured as a delivery outcome and bounds a test body", () => {
    expect(Schema.decodeUnknownSync(ScheduledTaskWebhookDeliveryOutcome)("captured")).toBe(
      "captured",
    );
    const decodeTest = Schema.decodeUnknownSync(ScheduledTaskTestWebhookInput);
    expect(
      decodeTest({ id: "task", body: "a".repeat(WEBHOOK_TEST_BODY_MAX_LENGTH) }).body,
    ).toHaveLength(WEBHOOK_TEST_BODY_MAX_LENGTH);
    expect(() =>
      decodeTest({ id: "task", body: "a".repeat(WEBHOOK_TEST_BODY_MAX_LENGTH + 1) }),
    ).toThrow();
    const queued = Schema.decodeUnknownSync(ScheduledTaskWebhookQueuedDeliveryResult)({
      deliveryId: "del-1",
    });
    expect(
      Schema.decodeUnknownSync(ScheduledTaskReplayWebhookDeliveryInput)({
        id: "task",
        deliveryId: queued.deliveryId,
      }).deliveryId,
    ).toBe("del-1");
    expect(WsRpcGroup.requests.has(WS_METHODS.scheduledTasksTestWebhook)).toBe(true);
    expect(WsRpcGroup.requests.has(WS_METHODS.scheduledTasksReplayWebhookDelivery)).toBe(true);
  });
});

describe("app event schedules", () => {
  it("round trips upserts while keeping the legacy view closed", () => {
    const value = {
      type: "app_event",
      provider: "slack",
      connectionId: "c",
      eventType: "message",
      config: { keywords: ["hello"] },
      sameConversation: true,
    };
    const decoded = Schema.decodeUnknownSync(ScheduledTaskUpsertSchedule)(value);
    expect(Schema.encodeSync(ScheduledTaskUpsertSchedule)(decoded)).toEqual(value);
    expect(() => Schema.decodeUnknownSync(ScheduledTaskSchedule)(value)).toThrow();
    expect(() =>
      Schema.decodeUnknownSync(ScheduledTaskUpsertSchedule)({
        ...value,
        config: { keywords: Array(33).fill("x") },
      }),
    ).toThrow();
  });
});
