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
  ScheduledTaskSchedule,
  ScheduledTaskTestWebhookInput,
  ScheduledTaskUpsertInput,
  ScheduledTaskUpsertSchedule,
  ScheduledTaskWebhookEndpoint,
  WEBHOOK_TEST_BODY_MAX_LENGTH,
} from "./scheduledTask.ts";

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

const publicInput = {
  title: "Synthetic schedule",
  prompt: "Synthetic prompt",
  enabled: true,
  schedule: { type: "interval", everyMs: 60000 },
  projectId: "project",
  workspaceStrategy: { type: "root" },
  modelSelection: { instanceId: "codex", model: "model" },
  runtimeMode: "full-access",
  interactionMode: "default",
};
const row = {
  ...publicInput,
  id: "task",
  threadId: null,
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

describe("scheduled task security, authority, and wire compatibility", () => {
  it("keeps legacy sub-minute persisted schedules readable", () => {
    expect(
      decodeSchedule({ type: "interval", everyMs: MIN_SCHEDULED_TASK_INTERVAL_MS - 1 }),
    ).toEqual({ type: "interval", everyMs: MIN_SCHEDULED_TASK_INTERVAL_MS - 1 });
  });

  it("rejects invalid webhook dedupe templates, filters, unknown signature schemes, and oversized test bodies", () => {
    for (const replayKey of ["literal", " ", "{{body.bad", "{{unknown.field}}"]) {
      expect(() => decodeUpsertSchedule({ type: "webhook", dedupe: { replayKey } })).toThrow();
      expect(() =>
        decodeUpsertSchedule({ type: "webhook", dedupe: { coalesceKey: replayKey } }),
      ).toThrow();
    }
    for (const filters of [
      [{ path: "", op: "exists" }],
      [{ path: "header.x-github-event", op: "exists" }],
      [{ path: "body.action", op: "in", value: [] }],
      [{ path: "body.action", op: "in", value: ["a,b"] }],
      [{ path: "body.action", op: "matches", value: "^opened$" }],
    ]) {
      expect(() => decodeUpsertSchedule({ type: "webhook", filters })).toThrow();
    }
    expect(() =>
      decodeUpsertSchedule({
        type: "webhook",
        signature: { header: "x-signature", encoding: "hex", prefix: "", scheme: "url_token" },
      }),
    ).toThrow();
    const decodeTest = Schema.decodeUnknownSync(ScheduledTaskTestWebhookInput);
    expect(
      decodeTest({ id: "task", body: "a".repeat(WEBHOOK_TEST_BODY_MAX_LENGTH) }).body,
    ).toHaveLength(WEBHOOK_TEST_BODY_MAX_LENGTH);
    expect(() =>
      decodeTest({ id: "task", body: "a".repeat(WEBHOOK_TEST_BODY_MAX_LENGTH + 1) }),
    ).toThrow();
  });

  it("forbids memoryGrantCeiling and forged lastRun on public upsert RPC while omitting default none on wire", () => {
    const persisted = Schema.decodeUnknownSync(ScheduledTask)(row);
    expect(persisted.memoryGrantCeiling).toBe("none");
    const json = Schema.fromJsonString(ScheduledTask);
    const encode = Schema.encodeSync(json);
    const decode = Schema.decodeSync(json);
    expect(JSON.parse(encode(persisted))).not.toHaveProperty("memoryGrantCeiling");
    const readTask = Schema.decodeUnknownSync(ScheduledTask)({
      ...row,
      memoryGrantCeiling: "read",
    });
    expect(JSON.parse(encode(readTask))).toHaveProperty("memoryGrantCeiling", "read");
    expect(decode(encode(readTask)).memoryGrantCeiling).toBe("read");

    expect(() =>
      Schema.decodeSync(ScheduledTaskUpsertInput)({ ...row, memoryGrantCeiling: "read_write" }),
    ).toThrow();
    const rpc = WsRpcGroup.requests.get(WS_METHODS.scheduledTasksUpsert)!;
    const decodeRpc = Schema.decodeUnknownSync(Schema.fromJsonString(rpc.payloadSchema));
    for (const memoryGrantCeiling of ["none", "read", "read_write"])
      expect(() => decodeRpc(JSON.stringify({ ...publicInput, memoryGrantCeiling }))).toThrow();

    const stripped = Schema.decodeUnknownSync(ScheduledTaskUpsertInput)({
      ...row,
      lastRun: { status: "completed" },
      firingId: "forged",
    });
    expect(stripped).not.toHaveProperty("lastRun");
    expect(stripped).not.toHaveProperty("firingId");
  });

  it("decodes routine recentRuns and future nested outcomes across shipped clients", () => {
    const task = {
      ...row,
      createdBy: "user",
      creationSource: "web",
      lastRunStatus: "running",
      runCount: 1,
    };
    expect(
      Schema.decodeUnknownSync(ScheduledTask)({ ...task, lastRun: { status: "future" } }).lastRun,
    ).toBeUndefined();
    const routine = {
      ...task,
      goatBotRoutine: true,
      recentRuns: [
        {
          firingId: "scheduled-task:goat-bot-check-in:thread:1:manual",
          status: "completed",
          requestedAt: task.createdAt,
          completedAt: task.updatedAt,
        },
      ],
    };
    const decodeList = Schema.decodeUnknownSync(Schema.fromJsonString(ScheduledTaskListResult));
    const wire = JSON.stringify({ tasks: [routine], timeZone: "Asia/Seoul" });
    const [decoded] = decodeList(wire).tasks;
    expect(decoded?.recentRuns).toEqual(routine.recentRuns);
    const { recentRuns: _recent, ...shipped } = decoded ?? {};
    expect(decodeShippedList(wire).tasks).toEqual([shipped]);
    const [badHistory] = decodeList(
      JSON.stringify({ tasks: [{ ...routine, recentRuns: { firingId: "firing" } }] }),
    ).tasks;
    expect(badHistory).toHaveProperty("id", "task");
    expect(badHistory).not.toHaveProperty("recentRuns");
  });

  it("keeps mcp_event, thread_event, and app_event schedules bounded and out of legacy app schedules", () => {
    const mcp = { type: "mcp_event", server: "github", eventKind: "notification" };
    const thread = { type: "thread_event", eventKind: "thread.completed" };
    const app = {
      type: "app_event",
      provider: "slack",
      connectionId: "c",
      eventType: "message",
      config: { keywords: ["hello"] },
      sameConversation: true,
    };
    for (const schedule of [mcp, thread, app]) {
      expect(decodeUpsertSchedule(schedule)).toEqual(schedule);
      expect(() => decodeSchedule(schedule)).toThrow();
    }
    for (const server of ["a..b", ".", "with space", "s".repeat(129)])
      expect(() => decodeUpsertSchedule({ ...mcp, server })).toThrow();
    expect(() =>
      decodeUpsertSchedule({
        ...mcp,
        filter: { payload: Array.from({ length: 17 }, (_, i) => ({ path: "k" + i, op: "exists" })) },
      }),
    ).toThrow();
    expect(() =>
      decodeUpsertSchedule({ ...app, config: { keywords: Array(33).fill("x") } }),
    ).toThrow();
  });
});
