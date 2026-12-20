import { IsoDateTime, NonNegativeInt, ProjectId, RunId, ThreadId } from "./baseSchemas.ts";
import { ProviderInstanceId } from "./providerInstance.ts";
import { ProviderInteractionMode, RuntimeMode } from "./providerPolicy.ts";
import { OrchestrationV2Actor, OrchestrationV2CreationSource } from "./orchestrationV2.ts";
import { ThreadLinkedPullRequest } from "./threadPullRequest.ts";
import { ThreadTitleRegeneration } from "./threadTitle.ts";
import { OrchestratorMcpReconcileFields } from "./orchestratorMcpReconcile.ts";
import * as Lineage from "./orchestratorMcpThreadLineage.ts";
import {
  OrchestratorMcpThreadListResult,
  OrchestratorMcpThreadReadResult,
  OrchestratorMcpThreadSearchResult,
  OrchestratorMcpThreadStatus,
  OrchestratorMcpThreadSearchMatch,
  OrchestratorMcpThreadTimelineItem,
} from "./orchestratorMcp.ts";
import { OrchestratorMcpThreadPullRequest } from "./orchestratorMcpThreadPullRequest.ts";
import { OrchestratorMcpCloudTask } from "./orchestratorMcpCloudTask.ts";
import { ThreadReplicaStatus } from "./threadReplica.ts";
import { ThreadResult } from "./threadResult.ts";
import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import { OrchestratorMcpListScheduledTasksResult } from "./orchestratorMcpScheduledTask.ts";
import {
  OrchestratorMcpScheduledTask,
  OrchestratorMcpScheduleTaskResult,
  OrchestratorMcpThreadReadInput,
  OrchestratorMcpScheduleTaskInput,
  OrchestratorMcpUpdateScheduledTaskInput,
  OrchestratorMcpCreateThreadsInput,
  OrchestratorMcpPendingRequestRespondInput,
  OrchestratorMcpPendingRequestRespondResult,
  OrchestratorMcpPendingRequestReadResult,
  OrchestratorMcpPendingRequestListInput,
  OrchestratorMcpLaunchedQuestionsResult,
  OrchestratorMcpThreadWaitResult,
  OrchestratorMcpDelegateTaskInput,
  OrchestratorMcpDelegateTaskResult,
  OrchestratorMcpReviewFindingsRecordInput,
  OrchestratorMcpReviewFindingsRecordResult,
  OrchestratorMcpReviewFindingsExportInput,
  OrchestratorMcpThreadWaitInput,
  OrchestratorMcpThreadRun,
  OrchestratorMcpThreadStatusResult,
} from "./orchestratorMcp.ts";

const decodePendingRequestRespondInput = Schema.decodeUnknownSync(
  OrchestratorMcpPendingRequestRespondInput,
);
const decodeScheduleTaskInput = Schema.decodeUnknownSync(OrchestratorMcpScheduleTaskInput);
const decodePendingRequestRespondResult = Schema.decodeUnknownSync(
  OrchestratorMcpPendingRequestRespondResult,
);
const decodePendingRequestReadResult = Schema.decodeUnknownSync(
  OrchestratorMcpPendingRequestReadResult,
);
const decodePendingRequestListInput = Schema.decodeUnknownSync(
  OrchestratorMcpPendingRequestListInput,
);
const decodeLaunchedQuestionsResult = Schema.decodeUnknownSync(
  OrchestratorMcpLaunchedQuestionsResult,
);
const decodeThreadWaitResult = Schema.decodeUnknownSync(OrchestratorMcpThreadWaitResult);
const decodeReviewFindingsRecordResult = Schema.decodeUnknownSync(
  OrchestratorMcpReviewFindingsRecordResult,
);
const decodeReviewFindingsExportInput = Schema.decodeUnknownSync(
  OrchestratorMcpReviewFindingsExportInput,
);

const decodeStrictCreateThreadsInput = Schema.decodeUnknownSync(OrchestratorMcpCreateThreadsInput, {
  onExcessProperty: "error",
});
const decodeDelegateTaskInput = Schema.decodeUnknownSync(OrchestratorMcpDelegateTaskInput);
const decodeDelegateTaskResult = Schema.decodeUnknownSync(OrchestratorMcpDelegateTaskResult);

it("bounds explicit question hosts and ignored wait request IDs", () => {
  const hosts = Array.from({ length: 16 }, (_, i) => `host-${i}`);
  expect(decodePendingRequestListInput({ scope: "launched", hosts }).hosts).toEqual(hosts);
  expect(() =>
    decodePendingRequestListInput({ scope: "launched", hosts: [...hosts, "extra"] }),
  ).toThrow();
  const ignoreRequestIds = Array.from({ length: 50 }, (_, i) => `question-${i}`);
  expect(decodeThreadWaitInput({ threadId: "thread", ignoreRequestIds }).ignoreRequestIds).toEqual(
    ignoreRequestIds,
  );
  expect(() =>
    decodeThreadWaitInput({ threadId: "thread", ignoreRequestIds: [...ignoreRequestIds, "extra"] }),
  ).toThrow();
  expect(() => decodeThreadWaitInput({ threadId: "thread", ignoreRequestIds: [""] })).toThrow();
  expect(
    decodeThreadWaitInput({ threadId: "thread", ignoreRequestIds: [] }).ignoreRequestIds,
  ).toEqual([]);
  expect(decodeThreadWaitInput({ threadId: "thread" })).not.toHaveProperty("ignoreRequestIds");
});

describe("orchestrator MCP contracts", () => {
  it("decodes cross-provider delegated task requests and durable results", () => {
    const request = decodeDelegateTaskInput({
      task: "Inspect the workspace and report the result.",
      target: {
        providerInstanceId: "claudeAgent",
        model: "claude-sonnet-4-6",
      },
      mode: "wait",
      timeoutMs: 5_000,
      clientRequestId: "delegate-1",
      runtimeMode: "inherit",
      interactionMode: "inherit",
    });
    const result = decodeDelegateTaskResult({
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
    });

    expect(request.target?.providerInstanceId).toBe("claudeAgent");
    expect(result.status).toBe("completed");
    expect(result.summary).toBe("Workspace inspected.");
    expect(result.pendingApproval).toBeNull();
    const pendingApproval = {
      requestId: "request-approval-1",
      kind: "command",
      runId: "run-child-1",
    };
    expect(
      decodeDelegateTaskResult({
        ...result,
        pendingApproval: { ...pendingApproval, input: { command: "private command" } },
      }).pendingApproval,
    ).toEqual(pendingApproval);
    expect(() =>
      decodeDelegateTaskResult({
        ...result,
        pendingApproval: { ...pendingApproval, kind: "user_input" },
      }),
    ).toThrow();
  });

  it("decodes remote workspaces and a nullable host-qualified task handle", () => {
    for (const workspace of [
      { type: "cwd" },
      { type: "worktree", branch: "feature/task" },
      { type: "existing_worktree", worktreePath: "/workspace/task" },
    ]) {
      const input = decodeDelegateTaskInput({
        task: "Inspect",
        target: { host: "build-box" },
        remote: { cwd: "/workspace/repo", workspace },
      });
      expect(input.remote?.workspace).toEqual(workspace);
      expect(input.target?.host).toBe("build-box");
    }
    const result = decodeDelegateTaskResult({
      taskId: "task",
      host: "build-box",
      childThreadId: null,
      childRunId: null,
      childNodeId: "task",
      status: "failed",
      workState: "result_available",
      hasPendingChildRuns: false,
      providerInstanceId: "codex",
      model: null,
      summary: "launch outcome unknown",
      resultContextTransferId: null,
      latestTerminalRunId: null,
      latestTerminalStatus: "failed",
      latestTerminalSummary: "launch outcome unknown",
      latestTerminalResultContextTransferId: null,
      hasPendingQuestion: false,
      pendingApproval: null,
      waitTimedOut: false,
    });
    expect(result.childThreadId).toBeNull();
    expect(result.reviewLedger).toBeUndefined();
    const reviewLedger = [
      {
        kind: "decision",
        entryId: "entry",
        findingId: "finding",
        severity: "low",
        cites: null,
        summary: "Review finding",
        decision: "accepted",
        evidence: null,
        recordedAt: "2026-10-17T00:00:00.000Z",
        recordedByRunId: null,
      },
    ];
    expect(decodeDelegateTaskResult({ ...result, reviewLedger }).reviewLedger).toEqual(
      reviewLedger,
    );
    expect(() =>
      decodeDelegateTaskInput({
        task: "Inspect",
        target: { host: " " },
        remote: { cwd: "/workspace/repo" },
      }),
    ).toThrow();
    expect(() =>
      decodeDelegateTaskInput({
        task: "Inspect",
        target: { host: "build-box" },
        remote: { cwd: " " },
      }),
    ).toThrow();
  });
});

it("advertises host only for delegation targets, not create_threads", () => {
  const createSchema = Schema.toJsonSchemaDocument(OrchestratorMcpCreateThreadsInput);
  const delegateSchema = Schema.toJsonSchemaDocument(OrchestratorMcpDelegateTaskInput);
  expect(JSON.stringify(createSchema)).not.toContain('"host"');
  expect(JSON.stringify(delegateSchema)).toContain('"host"');
  expect(() =>
    decodeStrictCreateThreadsInput({
      threads: [{ target: { host: "build-box" } }],
    }),
  ).toThrow();
});

it.each(["", " \n\t"])("explains how to fix a blank pending response reason (%j)", (reason) => {
  expect(() =>
    decodePendingRequestRespondInput({
      requestId: "request",
      answers: { q: "Yes" },
      reason,
    }),
  ).toThrow("Send reason with 1–2000 characters including non-whitespace text");
});

it("keeps single select, multi select, free text and provider-specific answer values unchanged", () => {
  const args = {
    requestId: "request",
    reason: "The user chose these settings.",
    answers: {
      color: "Blue",
      features: ["Fast", "Quiet"],
      notes: "  exact text\n",
      count: 2,
      enabled: true,
    },
  };
  expect(decodePendingRequestRespondInput(args)).toEqual(args);
  const jsonSchema = JSON.stringify(
    Schema.toJsonSchemaDocument(OrchestratorMcpPendingRequestRespondInput),
  );
  expect(jsonSchema).toContain("Answers keyed by question id");
  expect(jsonSchema).toContain("Required provenance shown to the user");
});

it("accepts only boolean relay claims and advertises them to MCP callers", () => {
  const args = { requestId: "request", answers: { q: "Yes" }, reason: "The user decided." };
  for (const relayedFromUser of [true, false]) {
    expect(decodePendingRequestRespondInput({ ...args, relayedFromUser })).toEqual({
      ...args,
      relayedFromUser,
    });
  }
  expect(decodePendingRequestRespondInput(args)).not.toHaveProperty("relayedFromUser");
  for (const relayedFromUser of ["true", 1, null]) {
    expect(() => decodePendingRequestRespondInput({ ...args, relayedFromUser })).toThrow();
  }
  expect(
    JSON.stringify(Schema.toJsonSchemaDocument(OrchestratorMcpPendingRequestRespondInput)),
  ).toContain("Set true when your answer relays the user's own decision.");
});
it("decodes pending tools and optional legacy result fields", () => {
  const args = {
    threadId: "thread",
    host: "box",
    requestId: "q",
    answers: { q: " exact\n" },
    reason: "Chosen for compatibility",
    respondedBy: {
      type: "agent",
      threadId: "launcher",
      environmentId: "foreign",
      title: null,
      reason: "Chosen for compatibility",
    },
  };
  expect(decodePendingRequestRespondInput(args)).toEqual(args);
  for (const reason of ["", " \n\t", "x".repeat(2001)]) {
    expect(() =>
      decodePendingRequestRespondInput({
        ...args,
        reason,
      }),
    ).toThrow();
    expect(() =>
      decodePendingRequestRespondInput({
        ...args,
        respondedBy: { ...args.respondedBy, reason },
      }),
    ).toThrow();
  }
  expect(decodePendingRequestRespondResult({ sequence: 1 })).toEqual({ sequence: 1 });
  const read = decodePendingRequestReadResult({
    requestId: "q",
    questions: [],
  });
  expect(read.status).toBeUndefined();
  expect(read.respondedBy).toBeUndefined();
  expect(
    decodePendingRequestListInput({
      scope: "launched",
      launcherThreadId: "launcher",
      launcherEnvironmentId: "origin",
    }),
  ).toMatchObject({ scope: "launched" });
});
it("keeps launched results distinct and requires environment identity", () => {
  const decode = decodeLaunchedQuestionsResult;
  expect(() => decode({ requestIds: [] })).toThrow();
  const question = {
    host: null,
    environmentId: "here",
    threadId: "thread",
    title: "Question",
    requestId: "q",
    questions: [],
    humanRequired: false,
  };
  expect(
    decode({ questions: [question], truncated: true, unavailableHosts: [] }).questions,
  ).toEqual([question]);
  expect(() =>
    decode({
      questions: [{ ...question, environmentId: null }],
      truncated: false,
      unavailableHosts: [],
    }),
  ).toThrow();
});
it("decodes optional question wait IDs without changing run status", () => {
  const decode = decodeThreadWaitResult;
  for (const status of ["running", "completed"]) {
    expect(
      decode({
        threadId: "thread",
        runId: "run",
        status,
        timedOut: false,
        pendingRequestIds: ["q"],
      }),
    ).toMatchObject({ status, pendingRequestIds: ["q"] });
  }
  expect(
    decode({ threadId: "thread", runId: "run", status: "completed", timedOut: false })
      .pendingRequestIds,
  ).toBeUndefined();
});

it("decodes review history without accepting server-owned outcome fields as input", () => {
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
  expect(decode({ taskId: "review", entries: [outcome] }).entries).toEqual([outcome]);
  expect(() =>
    decode({ taskId: "review", entries: [{ ...outcome, outcome: "unneeded" }] }),
  ).toThrow();
  const recorded = {
    ...decision,
    entryId: "entry",
    recordedAt: "2026-10-17T00:00:00.000Z",
    recordedByRunId: null,
  };
  expect(
    decodeReviewFindingsRecordResult({
      taskId: "review",
      reviewLedger: [recorded],
      findings: [{ decision: recorded, latestOutcome: null }],
    }).reviewLedger,
  ).toEqual([recorded]);
  const exportInput = decodeReviewFindingsExportInput;
  expect(
    exportInput({ from: "2026-10-16T00:00:00.000Z", to: "2026-10-17T00:00:00.000Z", limit: 1 })
      .limit,
  ).toBe(1);
  expect(() =>
    exportInput({ from: "2026-10-16T00:00:00.000Z", to: "2026-10-17T00:00:00.000Z", limit: 1_001 }),
  ).toThrow();
});

const decodeThreadWaitInput = Schema.decodeUnknownSync(OrchestratorMcpThreadWaitInput);

it("decodes terminal cause in status and recent runs with older-host omission", () => {
  const run = {
    runId: "run-1",
    ordinal: 1,
    status: "cancelled",
    providerInstanceId: "codex",
    model: "test",
    requestedAt: "2026-10-15T00:00:00.000Z",
    startedAt: null,
    completedAt: "2026-10-15T00:00:01.000Z",
  };
  const decodeRecentRuns = Schema.decodeUnknownSync(OrchestratorMcpThreadRun);
  const decodeStatus = Schema.decodeUnknownSync(OrchestratorMcpThreadStatusResult);
  const legacyStatus = {
    host: "local",
    threadId: "thread-1",
    title: "Test",
    phase: "cancelled",
    terminal: true,
    run: {
      runId: run.runId,
      status: run.status,
      requestedAt: run.requestedAt,
      startedAt: run.startedAt,
      completedAt: run.completedAt,
    },
    queuedRunId: null,
    pendingRequest: null,
    lastActivityAt: run.completedAt,
    lastMessage: null,
    lastError: null,
    watch: null,
  };
  expect(decodeRecentRuns(run)).not.toHaveProperty("terminationCause");
  expect(decodeStatus(legacyStatus).run).not.toHaveProperty("terminationCause");
  const cause = { kind: "server_restart" };
  expect(decodeRecentRuns({ ...run, terminationCause: cause }).terminationCause).toEqual(cause);
  expect(
    decodeStatus({ ...legacyStatus, run: { ...legacyStatus.run, terminationCause: cause } }).run
      ?.terminationCause,
  ).toEqual(cause);
});

it("preserves lastRun in MCP JSON and keeps legacy and future nested outcomes readable", () => {
  const task = {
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
  const codec = Schema.fromJsonString(OrchestratorMcpScheduledTask);
  const old = OrchestratorMcpScheduledTask.mapFields(({ lastRun: _lastRun, ...fields }) => fields);
  const decode = Schema.decodeUnknownSync(OrchestratorMcpScheduledTask);
  expect(decode(task).lastRun).toBeUndefined();
  for (const status of [
    "dispatching",
    "queued",
    "running",
    "completed",
    "failed",
    "interrupted",
    "cancelled",
    "rolled_back",
    "unknown",
  ]) {
    const lastRun = {
      firingId: "firing",
      dispatchStatus: "accepted",
      status,
      threadId: "thread",
      runId: "run",
      requestedAt: "2026-10-15T00:00:00.000Z",
      dispatchedAt: null,
      startedAt: null,
      completedAt: null,
    };
    const output = Schema.encodeSync(codec)(decode({ ...task, lastRun }));
    expect(Schema.decodeUnknownSync(codec)(output).lastRun).toEqual(lastRun);
    expect(Schema.decodeUnknownSync(Schema.fromJsonString(old))(output).lastRunStatus).toBe(
      "running",
    );
  }
  expect(decode({ ...task, lastRun: { status: "future" } }).lastRun).toBeUndefined();
});

it("adds lastRunError to MCP task output without breaking an older reader", () => {
  const task = {
    scheduledTaskId: "task",
    title: "Synthetic",
    prompt: "Synthetic",
    enabled: true,
    projectId: "project",
    boundThreadId: null,
    schedule: { type: "interval", everyMs: 60000 },
    nextRunAt: null,
    lastRunStatus: "failed",
  };
  const codec = Schema.fromJsonString(OrchestratorMcpScheduledTask);
  const old = OrchestratorMcpScheduledTask.mapFields(
    ({ lastRunError: _lastRunError, ...fields }) => fields,
  );
  const decode = Schema.decodeUnknownSync(codec);
  const output = JSON.stringify({ ...task, lastRunError: "Weekly usage limit reached" });
  expect(decode(output).lastRunError).toBe("Weekly usage limit reached");
  expect(decode(JSON.stringify(task)).lastRunError).toBeUndefined();
  expect(() => decode(JSON.stringify({ ...task, lastRunError: 404 }))).toThrow();
  expect(Schema.decodeUnknownSync(Schema.fromJsonString(old))(output).lastRunStatus).toBe("failed");
});

it("retains notification policy in MCP writes and future-policy task output", () => {
  const create = Schema.decodeUnknownSync(OrchestratorMcpScheduleTaskInput);
  const update = Schema.decodeUnknownSync(OrchestratorMcpUpdateScheduledTaskInput);
  const base = { prompt: "Synthetic", schedule: { type: "interval", everyMs: 60000 } };
  for (const notificationPolicy of ["all_runs", "failed_runs_only", "important_updates"]) {
    expect(create({ ...base, notificationPolicy }).notificationPolicy).toBe(notificationPolicy);
    expect(update({ scheduledTaskId: "task", notificationPolicy }).notificationPolicy).toBe(
      notificationPolicy,
    );
  }
  for (const notificationPolicy of [null, "future"])
    expect(() => create({ ...base, notificationPolicy })).toThrow();
  const task = {
    scheduledTaskId: "task",
    title: "Synthetic",
    prompt: "Synthetic",
    enabled: true,
    projectId: "project",
    boundThreadId: null,
    schedule: base.schedule,
    nextRunAt: null,
    lastRunStatus: "never",
    notificationPolicy: "future",
  };
  const codec = Schema.fromJsonString(OrchestratorMcpScheduledTask);
  const decodeTask = Schema.decodeUnknownSync(OrchestratorMcpScheduledTask);
  expect(
    Schema.decodeUnknownSync(codec)(Schema.encodeSync(codec)(decodeTask(task))).notificationPolicy,
  ).toBe("future");
});

// Reply schemas from origin/dev, retained to exercise older peers.
const OrchestratorMcpResultHost = Schema.optional(Schema.String);
const PreviousOrchestratorMcpThreadListItem = Schema.Struct({
  threadId: ThreadId,
  projectId: Schema.optional(ProjectId),
  host: OrchestratorMcpResultHost,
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
  ...Lineage.OrchestratorMcpThreadLineageItemFields,
  createdAt: IsoDateTime,
  updatedAt: IsoDateTime,
});

const PreviousOrchestratorMcpThreadListResult = Schema.Struct({
  /** Null when several projects are listed. */
  projectId: Schema.NullOr(ProjectId),
  host: OrchestratorMcpResultHost,
  /** The calling thread, or null when the caller is not a GOAT thread. */
  currentThreadId: Schema.NullOr(ThreadId),
  threads: Schema.Array(PreviousOrchestratorMcpThreadListItem),
  nextCursor: Schema.NullOr(NonNegativeInt),
  total: NonNegativeInt,
  /** For allHosts: whether more threads matched than were returned. */
  truncated: Schema.optional(Schema.Boolean),
  /** For allHosts: hosts that could not be listed, with why. */
  unavailableHosts: Schema.optional(
    Schema.Array(
      Schema.Struct({ host: Schema.String, code: Schema.String, message: Schema.String }),
    ),
  ),
});

const PreviousOrchestratorMcpThreadSearchResult = Schema.Struct({
  matches: Schema.Array(OrchestratorMcpThreadSearchMatch),
  nextCursor: Schema.NullOr(Schema.String),
  /** Whether an environment had more matching threads than one search scans. */
  truncated: Schema.Boolean,
  /** For hosts and allHosts: hosts that could not be searched, with why. */
  unavailableHosts: Schema.optional(
    Schema.Array(
      Schema.Struct({ host: Schema.String, code: Schema.String, message: Schema.String }),
    ),
  ),
});

const PreviousOrchestratorMcpThreadDetail = Schema.Struct({
  threadId: ThreadId,
  projectId: ProjectId,
  title: Schema.String,
  link: Schema.optional(Schema.String),
  createdBy: OrchestrationV2Actor,
  creationSource: OrchestrationV2CreationSource,
  status: OrchestratorMcpThreadStatus,
  latestRunId: Schema.NullOr(RunId),
  activeRunId: Schema.NullOr(RunId),
  providerInstanceId: ProviderInstanceId,
  model: Schema.String,
  runtimeMode: RuntimeMode,
  interactionMode: ProviderInteractionMode,
  linkedPullRequest: Schema.NullOr(ThreadLinkedPullRequest),
  pullRequests: Schema.optional(Schema.Array(OrchestratorMcpThreadPullRequest)),
  titleRegeneration: Schema.NullOr(ThreadTitleRegeneration),
  branch: Schema.NullOr(Schema.String),
  worktreePath: Schema.NullOr(Schema.String),
  parentThreadId: Schema.NullOr(ThreadId),
  relationshipToParent: Schema.NullOr(Schema.Literals(["fork", "subagent"])),
  runCount: NonNegativeInt,
  itemCount: NonNegativeInt,
  pendingRequestCount: NonNegativeInt,
  archived: Schema.Boolean,
  settled: Schema.Boolean,
  settledAt: Schema.NullOr(IsoDateTime),
  snoozed: Schema.Boolean,
  snoozedUntil: Schema.NullOr(IsoDateTime),
  ...OrchestratorMcpReconcileFields.thread,
  createdAt: IsoDateTime,
  updatedAt: IsoDateTime,
});

const PreviousOrchestratorMcpThreadReadResult = Schema.Struct({
  replicaStatus: Schema.optional(ThreadReplicaStatus),
  cloudTask: Schema.optional(OrchestratorMcpCloudTask),
  host: OrchestratorMcpResultHost,
  thread: PreviousOrchestratorMcpThreadDetail,
  recentRuns: Schema.Array(OrchestratorMcpThreadRun),
  items: Schema.Array(OrchestratorMcpThreadTimelineItem),
  nextPosition: Schema.NullOr(NonNegativeInt),
  hasMore: Schema.Boolean,
  /**
   * The latest run's structured result; null before the thread's first run.
   * Optional because hosts running an older GOAT do not send it.
   */
  result: Schema.optional(Schema.NullOr(ThreadResult)),
  ...Lineage.OrchestratorMcpThreadReadSummaryFields,
});

it("decodes list, detail and search replies across peer versions", () => {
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
  const read = { thread: detail, recentRuns: [], items: [], nextPosition: null, hasMore: false };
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
  const pairs = [
    [
      PreviousOrchestratorMcpThreadListResult,
      OrchestratorMcpThreadListResult,
      list,
      { ...list, threads: [{ ...common, ...additions }] },
    ],
    [
      PreviousOrchestratorMcpThreadReadResult,
      OrchestratorMcpThreadReadResult,
      read,
      { ...read, thread: { ...detail, ...additions }, earlierPosition: 3 },
    ],
    [
      PreviousOrchestratorMcpThreadSearchResult,
      OrchestratorMcpThreadSearchResult,
      search,
      { ...search, currentThreadId: "thread-1" },
    ],
  ] as const;
  for (const [previous, current, olderReply, newReply] of pairs) {
    expect(() => Schema.decodeUnknownSync(previous)(newReply)).not.toThrow();
    expect(() => Schema.decodeUnknownSync(current)(olderReply)).not.toThrow();
    expect(Schema.decodeUnknownSync(current)(newReply)).toEqual(newReply);
  }
});

const decodeThreadReadResult = Schema.decodeUnknownSync(OrchestratorMcpThreadReadResult);
const decodePreviousThreadReadResult = Schema.decodeUnknownSync(
  PreviousOrchestratorMcpThreadReadResult,
);

it("decodes a thread read from an older host without lastTitleRegeneration, and a newer one with it", () => {
  const detail = {
    threadId: "thread-1",
    projectId: "project-1",
    title: "Example",
    createdBy: "user",
    creationSource: "web",
    status: "idle",
    latestRunId: null,
    activeRunId: null,
    providerInstanceId: "codex",
    model: "model",
    runtimeMode: "full-access",
    interactionMode: "default",
    linkedPullRequest: null,
    titleRegeneration: null,
    branch: null,
    worktreePath: null,
    parentThreadId: null,
    relationshipToParent: null,
    runCount: 0,
    itemCount: 0,
    pendingRequestCount: 0,
    archived: false,
    settled: false,
    settledAt: null,
    snoozed: false,
    snoozedUntil: null,
    createdAt: "2026-01-01T00:00:00.000Z",
    updatedAt: "2026-01-01T00:00:00.000Z",
  };
  const olderReply = {
    thread: detail,
    recentRuns: [],
    items: [],
    nextPosition: null,
    hasMore: false,
  };
  const lastTitleRegeneration = {
    status: "failed",
    message: "model unavailable",
    requestId: "command-1",
    completedAt: "2026-01-01T00:01:00.000Z",
  };
  const newReply = { ...olderReply, thread: { ...detail, lastTitleRegeneration } };
  expect(decodeThreadReadResult(olderReply).thread.lastTitleRegeneration).toBeUndefined();
  expect(decodeThreadReadResult(newReply).thread.lastTitleRegeneration).toEqual(
    lastTitleRegeneration,
  );
  expect(() => decodePreviousThreadReadResult(newReply)).not.toThrow();
});

it("thread reads start at the oldest item with afterPosition -1 and page back with beforePosition", () => {
  const decode = Schema.decodeUnknownSync(OrchestratorMcpThreadReadInput);
  expect(decode({ threadId: "thread-1", afterPosition: -1 }).afterPosition).toBe(-1);
  expect(decode({ threadId: "thread-1", beforePosition: 4 }).beforePosition).toBe(4);
  expect(() => decode({ threadId: "thread-1", afterPosition: -2 })).toThrow();
  expect(() => decode({ threadId: "thread-1", beforePosition: -1 })).toThrow();
  expect(decode({ threadId: "thread-1", maxCharsPerItem: 50_000 }).maxCharsPerItem).toBe(20_000);
});

it("rejects a nonboolean schedule binding and advertises the cross-project default", () => {
  const base = { prompt: "Synthetic", schedule: { type: "interval", everyMs: 60000 } };
  expect(() => decodeScheduleTaskInput({ ...base, bindToCurrentThread: "true" })).toThrow();
  expect(JSON.stringify(Schema.toJsonSchemaDocument(OrchestratorMcpScheduleTaskInput))).toContain(
    "true in own project, else false",
  );
});

it("decodes a running-task next written by another version", () => {
  const next = "Completion wakes this thread, so end your turn. Do not wait on it or poll it.";
  expect(
    decodeThreadWaitResult({
      threadId: "thread-child-1",
      runId: "run-child-1",
      status: "running",
      timedOut: true,
      next,
    }).next,
  ).toBe(next);
});

it("contract: a thread read's pull request entry from an older server, without watch state, still decodes", () => {
  // The CLI and fleet health decode thread reads from servers that may predate the watch fields.
  const decode = Schema.decodeUnknownSync(OrchestratorMcpThreadPullRequest);
  const older = {
    host: "github.com",
    repository: "acme/web",
    number: 1,
    url: "https://github.com/acme/web/pull/1",
    source: "agent",
    state: "open",
  };
  expect(decode(older)).toEqual(older);
  expect(
    decode({ ...older, watching: true, watchStartedAt: "2026-08-04T11:30:00.000Z" }),
  ).toMatchObject({ watching: true, watchStartedAt: "2026-08-04T11:30:00.000Z" });
});

it("decodes a running-task next in a newer host's wording", () => {
  const next = "Completion wakes this thread. Wording a newer host sends.";
  expect(
    decodeThreadWaitResult({
      threadId: "thread-child-1",
      runId: "run-child-1",
      status: "running",
      timedOut: true,
      next,
    }).next,
  ).toBe(next);
});

describe("mcp_event schedules on the MCP surface", () => {
  const mcpEvent = { type: "mcp_event", server: "github", eventKind: "resources_updated" };

  it("lets an update clear the filter with null and keeps the filter on create", () => {
    const update = Schema.decodeUnknownSync(OrchestratorMcpUpdateScheduledTaskInput);
    expect(update({ scheduledTaskId: "task", schedule: { ...mcpEvent, filter: null } }).schedule).toEqual({
      ...mcpEvent,
      filter: null,
    });
    expect(
      update({
        scheduledTaskId: "task",
        schedule: { ...mcpEvent, filter: { uriPrefix: "repo://" } },
      }).schedule,
    ).toEqual({ ...mcpEvent, filter: { uriPrefix: "repo://" } });
    const create = Schema.decodeUnknownSync(OrchestratorMcpScheduleTaskInput);
    expect(create({ prompt: "Look", schedule: mcpEvent }).schedule).toEqual(mcpEvent);
  });

  it("decodes mcp_event tasks in schedule.create and schedule.list results", () => {
    const task = {
      scheduledTaskId: "task-mcp",
      title: "On change",
      prompt: "Look",
      enabled: true,
      projectId: "project",
      boundThreadId: null,
      schedule: { ...mcpEvent, filter: { payload: [{ path: "state", op: "equals", value: "crashed" }] } },
      nextRunAt: null,
      lastRunStatus: "never",
    };
    expect(Schema.decodeUnknownSync(OrchestratorMcpScheduleTaskResult)(task).schedule.type).toBe(
      "mcp_event",
    );
    const listed = Schema.decodeUnknownSync(OrchestratorMcpListScheduledTasksResult)({ tasks: [task] });
    expect(listed.tasks[0]?.schedule).toEqual(task.schedule);
  });
});

describe("thread_event schedules on the MCP surface", () => {
  const threadEvent = { type: "thread_event", eventKind: "thread.failed" };

  it("decodes create and update inputs, including filter null on update", () => {
    const create = Schema.decodeUnknownSync(OrchestratorMcpScheduleTaskInput);
    expect(create({ prompt: "Triage", schedule: threadEvent }).schedule).toEqual(threadEvent);
    const update = Schema.decodeUnknownSync(OrchestratorMcpUpdateScheduledTaskInput);
    expect(
      update({ scheduledTaskId: "task", schedule: { ...threadEvent, filter: null } }).schedule,
    ).toEqual({ ...threadEvent, filter: null });
  });

  it("decodes thread_event tasks in schedule.create and schedule.list results", () => {
    const task = {
      scheduledTaskId: "task-thread",
      title: "On failure",
      prompt: "Triage",
      enabled: true,
      projectId: "project",
      boundThreadId: null,
      schedule: threadEvent,
      nextRunAt: null,
      lastRunStatus: "never",
    };
    expect(Schema.decodeUnknownSync(OrchestratorMcpScheduleTaskResult)(task).schedule).toEqual(
      threadEvent,
    );
    expect(
      Schema.decodeUnknownSync(OrchestratorMcpListScheduledTasksResult)({ tasks: [task] }).tasks[0]
        ?.schedule,
    ).toEqual(threadEvent);
  });
});
