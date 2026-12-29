import { IsoDateTime, NonNegativeInt, ProjectId, RunId, ThreadId } from "./baseSchemas.ts";
import { ProviderInstanceId } from "./providerInstance.ts";
import { ProviderInteractionMode, RuntimeMode } from "./providerPolicy.ts";
import { OrchestrationV2Actor, OrchestrationV2CreationSource } from "./orchestrationV2.ts";
import { ThreadLinkedPullRequest } from "./threadPullRequest.ts";
import { ThreadTitleRegeneration } from "./threadTitle.ts";
import { OrchestratorMcpReconcileFields } from "./orchestratorMcpReconcile.ts";
import * as Lineage from "./orchestratorMcpThreadLineage.ts";
import {
  OrchestratorMcpCreateThreadsInput,
  OrchestratorMcpDelegateTaskInput,
  OrchestratorMcpDelegateTaskResult,
  OrchestratorMcpPendingRequestListInput,
  OrchestratorMcpReviewFindingsExportInput,
  OrchestratorMcpReviewFindingsRecordInput,
  OrchestratorMcpScheduledTask,
  OrchestratorMcpThreadListResult,
  OrchestratorMcpThreadReadInput,
  OrchestratorMcpThreadReadResult,
  OrchestratorMcpThreadRun,
  OrchestratorMcpThreadSearchMatch,
  OrchestratorMcpThreadSearchResult,
  OrchestratorMcpThreadStatus,
  OrchestratorMcpThreadTimelineItem,
  OrchestratorMcpThreadWaitInput,
} from "./orchestratorMcp.ts";
import { OrchestratorMcpThreadPullRequest } from "./orchestratorMcpThreadPullRequest.ts";
import { OrchestratorMcpCloudTask } from "./orchestratorMcpCloudTask.ts";
import { ThreadReplicaStatus } from "./threadReplica.ts";
import { ThreadResult } from "./threadResult.ts";
import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

const decodePendingRequestListInput = Schema.decodeUnknownSync(
  OrchestratorMcpPendingRequestListInput,
);
const decodeThreadWaitInput = Schema.decodeUnknownSync(OrchestratorMcpThreadWaitInput);
const decodeStrictCreateThreadsInput = Schema.decodeUnknownSync(OrchestratorMcpCreateThreadsInput, {
  onExcessProperty: "error",
});
const decodeDelegateTaskResult = Schema.decodeUnknownSync(OrchestratorMcpDelegateTaskResult);

describe("orchestrator MCP security, bounds, and authority contracts", () => {
  it("bounds explicit question hosts, ignored wait request IDs, and read pagination/clamping", () => {
    const hosts = Array.from({ length: 16 }, (_, i) => `host-${i}`);
    expect(decodePendingRequestListInput({ scope: "launched", hosts }).hosts).toEqual(hosts);
    expect(() =>
      decodePendingRequestListInput({ scope: "launched", hosts: [...hosts, "extra"] }),
    ).toThrow();
    const ignoreRequestIds = Array.from({ length: 50 }, (_, i) => `question-${i}`);
    expect(
      decodeThreadWaitInput({ threadId: "thread", ignoreRequestIds }).ignoreRequestIds,
    ).toEqual(ignoreRequestIds);
    expect(() =>
      decodeThreadWaitInput({
        threadId: "thread",
        ignoreRequestIds: [...ignoreRequestIds, "extra"],
      }),
    ).toThrow();
    const decodeRead = Schema.decodeUnknownSync(OrchestratorMcpThreadReadInput);
    expect(decodeRead({ threadId: "thread-1", afterPosition: -1 }).afterPosition).toBe(-1);
    expect(() => decodeRead({ threadId: "thread-1", afterPosition: -2 })).toThrow();
    expect(() => decodeRead({ threadId: "thread-1", beforePosition: -1 })).toThrow();
    expect(decodeRead({ threadId: "thread-1", maxCharsPerItem: 50_000 }).maxCharsPerItem).toBe(
      20_000,
    );
  });

  it("strips private command input from pendingApproval and rejects non-approval kinds", () => {
    const base = {
      taskId: "node-task-1",
      childThreadId: "thread-child-1",
      childRunId: "run-child-1",
      childNodeId: "node-task-1",
      status: "completed",
      workState: "result_available",
      hasPendingChildRuns: false,
      providerInstanceId: "claudeAgent",
      model: "claude-sonnet-4-6",
      summary: "Workspace inspected.",
      resultContextTransferId: "context-transfer-result-1",
      latestTerminalRunId: "run-child-1",
      latestTerminalStatus: "completed",
      latestTerminalSummary: "Workspace inspected.",
      latestTerminalResultContextTransferId: "context-transfer-result-1",
      hasPendingQuestion: false,
      pendingApproval: null,
      waitTimedOut: false,
    };
    const pendingApproval = {
      requestId: "request-approval-1",
      kind: "command",
      runId: "run-child-1",
    };
    expect(
      decodeDelegateTaskResult({
        ...base,
        pendingApproval: { ...pendingApproval, input: { command: "private command" } },
      }).pendingApproval,
    ).toEqual(pendingApproval);
    expect(() =>
      decodeDelegateTaskResult({
        ...base,
        pendingApproval: { ...pendingApproval, kind: "user_input" },
      }),
    ).toThrow();
  });

  it("advertises host only for delegation targets, not create_threads", () => {
    const createSchema = Schema.toJsonSchemaDocument(OrchestratorMcpCreateThreadsInput);
    const delegateSchema = Schema.toJsonSchemaDocument(OrchestratorMcpDelegateTaskInput);
    expect(JSON.stringify(createSchema)).not.toContain('"host"');
    expect(JSON.stringify(delegateSchema)).toContain('"host"');
    expect(() =>
      decodeStrictCreateThreadsInput({ threads: [{ target: { host: "build-box" } }] }),
    ).toThrow();
  });

  it("rejects forged server-owned review ledger fields and caps export limit", () => {
    const decode = Schema.decodeUnknownSync(OrchestratorMcpReviewFindingsRecordInput, {
      onExcessProperty: "error",
    });
    const decision = {
      kind: "decision",
      findingId: "finding",
      severity: "critical",
      cites: "a.ts:1",
      summary: "Guard the edge",
      decision: "accepted",
      evidence: null,
    };
    expect(decode({ taskId: "review", entries: [decision] }).entries).toEqual([decision]);
    expect(() => decode({ taskId: "review", entries: [] })).toThrow();
    expect(() =>
      decode({ taskId: "review", entries: [{ ...decision, entryId: "forged" }] }),
    ).toThrow();
    const outcome = {
      kind: "outcome",
      findingId: "finding",
      link: { kind: "test", ref: "failure.test.ts" },
    };
    expect(() =>
      decode({ taskId: "review", entries: [{ ...outcome, outcome: "unneeded" }] }),
    ).toThrow();
    const exportInput = Schema.decodeUnknownSync(OrchestratorMcpReviewFindingsExportInput);
    expect(() =>
      exportInput({
        from: "2026-10-16T00:00:00.000Z",
        to: "2026-10-17T00:00:00.000Z",
        limit: 1_001,
      }),
    ).toThrow();
  });
});

describe("orchestrator MCP wire compatibility across peer versions", () => {
  const scheduledTask = {
    scheduledTaskId: "task",
    title: "Synthetic",
    prompt: "Synthetic",
    enabled: true,
    projectId: "project",
    boundThreadId: null,
    schedule: { type: "interval", everyMs: 60000 },
    nextRunAt: null,
    lastRunStatus: "running",
  };

  it("preserves lastRun in MCP JSON and drops unknown future nested outcomes", () => {
    const codec = Schema.fromJsonString(OrchestratorMcpScheduledTask);
    const old = OrchestratorMcpScheduledTask.mapFields(({ lastRun: _lastRun, ...fields }) => fields);
    const decode = Schema.decodeUnknownSync(OrchestratorMcpScheduledTask);
    expect(decode(scheduledTask).lastRun).toBeUndefined();
    const lastRun = {
      firingId: "firing",
      dispatchStatus: "accepted",
      status: "completed",
      threadId: "thread",
      runId: "run",
      requestedAt: "2026-10-15T00:00:00.000Z",
      dispatchedAt: null,
      startedAt: null,
      completedAt: null,
    };
    const output = Schema.encodeSync(codec)(decode({ ...scheduledTask, lastRun }));
    expect(Schema.decodeUnknownSync(codec)(output).lastRun).toEqual(lastRun);
    expect(Schema.decodeUnknownSync(Schema.fromJsonString(old))(output).lastRunStatus).toBe(
      "running",
    );
    expect(decode({ ...scheduledTask, lastRun: { status: "future" } }).lastRun).toBeUndefined();
  });

  it("decodes list, detail, search, and PR watch replies across peer versions", () => {
    const OrchestratorMcpResultHost = Schema.optional(Schema.String);
    const previousThreadFields = {
      threadId: ThreadId,
      title: Schema.String,
      link: Schema.optional(Schema.String),
      createdBy: OrchestrationV2Actor,
      creationSource: OrchestrationV2CreationSource,
      status: OrchestratorMcpThreadStatus,
      latestRunId: Schema.NullOr(RunId),
      providerInstanceId: ProviderInstanceId,
      model: Schema.String,
      runtimeMode: RuntimeMode,
      interactionMode: ProviderInteractionMode,
      linkedPullRequest: Schema.NullOr(ThreadLinkedPullRequest),
      pullRequests: Schema.optional(Schema.Array(OrchestratorMcpThreadPullRequest)),
      settled: Schema.Boolean,
      settledAt: Schema.NullOr(IsoDateTime),
      snoozed: Schema.Boolean,
      snoozedUntil: Schema.NullOr(IsoDateTime),
      parentThreadId: Schema.NullOr(ThreadId),
      relationshipToParent: Schema.NullOr(Schema.Literals(["fork", "subagent"])),
      itemCount: NonNegativeInt,
      createdAt: IsoDateTime,
      updatedAt: IsoDateTime,
    };
    const unavailableHosts = Schema.optional(
      Schema.Array(
        Schema.Struct({ host: Schema.String, code: Schema.String, message: Schema.String }),
      ),
    );
    const PreviousList = Schema.Struct({
      projectId: Schema.NullOr(ProjectId),
      host: OrchestratorMcpResultHost,
      currentThreadId: Schema.NullOr(ThreadId),
      threads: Schema.Array(
        Schema.Struct({
          ...previousThreadFields,
          projectId: Schema.optional(ProjectId),
          host: OrchestratorMcpResultHost,
          ...Lineage.OrchestratorMcpThreadLineageItemFields,
        }),
      ),
      nextCursor: Schema.NullOr(NonNegativeInt),
      total: NonNegativeInt,
      truncated: Schema.optional(Schema.Boolean),
      unavailableHosts,
    });
    const PreviousSearch = Schema.Struct({
      matches: Schema.Array(OrchestratorMcpThreadSearchMatch),
      nextCursor: Schema.NullOr(Schema.String),
      truncated: Schema.Boolean,
      unavailableHosts,
    });
    const PreviousRead = Schema.Struct({
      replicaStatus: Schema.optional(ThreadReplicaStatus),
      cloudTask: Schema.optional(OrchestratorMcpCloudTask),
      host: OrchestratorMcpResultHost,
      thread: Schema.Struct({
        ...previousThreadFields,
        projectId: ProjectId,
        activeRunId: Schema.NullOr(RunId),
        titleRegeneration: Schema.NullOr(ThreadTitleRegeneration),
        branch: Schema.NullOr(Schema.String),
        worktreePath: Schema.NullOr(Schema.String),
        runCount: NonNegativeInt,
        pendingRequestCount: NonNegativeInt,
        archived: Schema.Boolean,
        ...OrchestratorMcpReconcileFields.thread,
      }),
      recentRuns: Schema.Array(OrchestratorMcpThreadRun),
      items: Schema.Array(OrchestratorMcpThreadTimelineItem),
      nextPosition: Schema.NullOr(NonNegativeInt),
      hasMore: Schema.Boolean,
      result: Schema.optional(Schema.NullOr(ThreadResult)),
      ...Lineage.OrchestratorMcpThreadReadSummaryFields,
    });
    const common = {
      threadId: "thread-1",
      projectId: "project-1",
      title: "Example",
      createdBy: "user",
      creationSource: "web",
      status: "idle",
      latestRunId: null,
      providerInstanceId: "codex",
      model: "model",
      runtimeMode: "full-access",
      interactionMode: "default",
      linkedPullRequest: null,
      settled: false,
      settledAt: null,
      snoozed: false,
      snoozedUntil: null,
      parentThreadId: null,
      relationshipToParent: null,
      itemCount: 0,
      createdAt: "2026-01-01T00:00:00.000Z",
      updatedAt: "2026-01-01T00:00:00.000Z",
    };
    const detail = {
      ...common,
      activeRunId: null,
      titleRegeneration: null,
      branch: null,
      worktreePath: null,
      runCount: 0,
      pendingRequestCount: 0,
      archived: false,
    };
    const list = {
      projectId: "project-1",
      currentThreadId: null,
      threads: [common],
      nextCursor: null,
      total: 1,
    };
    const read = {
      thread: detail,
      recentRuns: [],
      items: [],
      nextPosition: null,
      hasMore: false,
    };
    const search = {
      matches: [
        {
          threadId: "thread-1",
          projectId: "project-1",
          projectTitle: "Project",
          title: "Example",
          status: "idle",
          updatedAt: common.updatedAt,
          archived: false,
          source: "title",
          snippet: "Example",
          messageCreatedAt: null,
        },
      ],
      nextCursor: null,
      truncated: false,
    };
    const additions = {
      blockedOnThreadWait: true,
      pendingBackgroundTasks: [{ taskId: "task-1", kind: "command", awaited: true }],
    };
    for (const [previous, current, olderReply, newReply] of [
      [
        PreviousList,
        OrchestratorMcpThreadListResult,
        list,
        { ...list, threads: [{ ...common, ...additions }] },
      ],
      [
        PreviousRead,
        OrchestratorMcpThreadReadResult,
        read,
        { ...read, thread: { ...detail, ...additions }, earlierPosition: 3 },
      ],
      [
        PreviousSearch,
        OrchestratorMcpThreadSearchResult,
        search,
        { ...search, currentThreadId: "thread-1" },
      ],
    ] as const) {
      expect(() => Schema.decodeUnknownSync(previous)(newReply)).not.toThrow();
      expect(() => Schema.decodeUnknownSync(current)(olderReply)).not.toThrow();
      expect(Schema.decodeUnknownSync(current)(newReply)).toEqual(newReply);
    }
    const decodePr = Schema.decodeUnknownSync(OrchestratorMcpThreadPullRequest);
    const olderPr = {
      host: "github.com",
      repository: "acme/web",
      number: 1,
      url: "https://github.com/acme/web/pull/1",
      source: "agent",
      state: "open",
    };
    expect(decodePr(olderPr)).toEqual(olderPr);
    expect(
      decodePr({ ...olderPr, watching: true, watchStartedAt: "2026-08-04T11:30:00.000Z" }),
    ).toMatchObject({ watching: true });
  });
});
