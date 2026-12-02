import { assert, it } from "@effect/vitest";
import {
  EnvironmentId,
  EventId,
  MessageId,
  NodeId,
  type OrchestrationV2AppThread,
  type OrchestrationV2Run,
  type OrchestrationV2RuntimeRequest,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderThreadId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  TurnItemId,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import {
  isAutoSettlementCandidate,
  isSnoozed,
  resolveAutoSettlementAt,
} from "./ThreadSettlementService.ts";

const layerSql = ProjectionStore.layer.pipe(Layer.provideMerge(SqlitePersistence.layerMemory));
const now = DateTime.makeUnsafe("2026-09-04T12:00:00Z");
const old = DateTime.subtract(now, { days: 10 });
const providerInstanceId = ProviderInstanceId.make("codex");
const modelSelection = { instanceId: providerInstanceId, model: "test-model" };

const createThread = Effect.fn(function* (
  name: string,
  overrides: Partial<OrchestrationV2AppThread> = {},
) {
  const store = yield* ProjectionStore.ProjectionStoreV2;
  const threadId = ThreadId.make(`thread:settlement:${name}`);
  const thread: OrchestrationV2AppThread = {
    createdBy: "user",
    creationSource: "web",
    id: threadId,
    projectId: ProjectId.make("project:settlement"),
    title: name,
    providerInstanceId,
    modelSelection,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: "feature",
    worktreePath: null,
    activeProviderThreadId: null,
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: threadId },
    forkedFrom: null,
    createdAt: old,
    updatedAt: old,
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
    ...overrides,
  };
  yield* store.apply({
    id: EventId.make(`event:${threadId}`),
    type: "thread.created",
    threadId,
    occurredAt: old,
    payload: thread,
  });
  return threadId;
});

const createRun = Effect.fn(function* (
  threadId: ThreadId,
  status: OrchestrationV2Run["status"] = "completed",
  ordinal = 1,
) {
  const store = yield* ProjectionStore.ProjectionStoreV2;
  const runId = RunId.make(`run:${threadId}:${ordinal}`);
  yield* store.apply({
    id: EventId.make(`event:${runId}`),
    type: "run.created",
    threadId,
    occurredAt: old,
    payload: {
      id: runId,
      threadId,
      ordinal,
      providerInstanceId,
      modelSelection,
      providerThreadId: null,
      userMessageId: MessageId.make(`message:${runId}`),
      rootNodeId: null,
      activeAttemptId: null,
      status,
      requestedAt: old,
      startedAt: status === "queued" ? null : old,
      completedAt: ["completed", "rolled_back", "failed"].includes(status) ? old : null,
      checkpointId: null,
      contextHandoffId: null,
    },
  });
  return runId;
});

const createItem = Effect.fn(function* (
  threadId: ThreadId,
  runId: RunId,
  status: "idle" | "running" | "completed",
  persistent = false,
) {
  const store = yield* ProjectionStore.ProjectionStoreV2;
  yield* store.apply({
    id: EventId.make(`event:item:${runId}`),
    type: "turn-item.updated",
    threadId,
    occurredAt: old,
    payload: {
      id: TurnItemId.make(`item:${runId}`),
      threadId,
      runId,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 1,
      type: "dynamic_tool",
      status,
      title: null,
      startedAt: old,
      completedAt: status === "completed" ? old : null,
      updatedAt: old,
      toolName: "background",
      input: persistent ? { persistent: true } : null,
      output: null,
    },
  });
});

it.effect.each([["sql", layerSql]] as const)(
  "%s: pending approvals wake a snoozed question even with older creation times",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const threadId = yield* createThread("snoozed-question-approval", {
        snoozedAt: now,
        snoozedUntil: DateTime.add(now, { days: 1 }),
      });
      const question: OrchestrationV2RuntimeRequest = {
        id: RuntimeRequestId.make("question"),
        nodeId: NodeId.make("node:question"),
        providerTurnId: null,
        nativeRequestRef: null,
        kind: "user_input",
        status: "pending",
        responseCapability: { type: "message" },
        createdAt: DateTime.subtract(now, { hours: 1 }),
        resolvedAt: null,
      };
      const approval: OrchestrationV2RuntimeRequest = {
        ...question,
        id: RuntimeRequestId.make("approval"),
        kind: "command",
        createdAt: old,
      };
      const newerApproval = {
        ...approval,
        id: RuntimeRequestId.make("newer-approval"),
        createdAt: DateTime.add(old, { hours: 1 }),
      };
      const setRequest = (request: OrchestrationV2RuntimeRequest) =>
        store.apply({
          id: EventId.make(`event:${request.id}:${request.status}`),
          type: "runtime-request.updated",
          threadId,
          occurredAt: now,
          payload: request,
        });
      const assertPending = (expected: RuntimeRequestId, snoozed: boolean) =>
        Effect.gen(function* () {
          const snapshot = yield* store.getShellSnapshot();
          const shell = snapshot.threads.find((thread) => thread.id === threadId)!;
          const projection = yield* store.getThreadProjection(threadId);
          for (const candidate of [shell, ProjectionStore.threadShellFromProjection(projection)]) {
            assert.equal(candidate.pendingRuntimeRequest?.id, expected);
            assert.equal(isSnoozed(candidate, DateTime.toEpochMillis(now)), snoozed);
          }
        });
      yield* setRequest({
        ...question,
        id: RuntimeRequestId.make("older-question"),
        createdAt: old,
      });
      yield* setRequest(question);
      yield* assertPending(question.id, true);

      // A request becoming pending can retain a creation time older than the snooze.
      yield* setRequest(approval);
      yield* assertPending(approval.id, false);
      yield* setRequest(newerApproval);
      yield* assertPending(newerApproval.id, false);
      yield* setRequest({ ...newerApproval, status: "resolved", resolvedAt: now });
      yield* assertPending(approval.id, false);
      yield* setRequest({ ...approval, status: "resolved", resolvedAt: now });
      yield* assertPending(question.id, true);
    }).pipe(Effect.provide(testLayer)),
);

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)(
  "%s: newer waiting handoffs wake a snooze with an older waiting secret",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const threadId = yield* createThread("handoff-after-secret", {
        snoozedAt: now,
        snoozedUntil: DateTime.add(now, { days: 1 }),
      });
      const runId = yield* createRun(threadId, "running");
      const nodeId = NodeId.make("node:waiting-input");
      const common = {
        threadId,
        runId,
        nodeId,
        providerThreadId: null,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        status: "waiting" as const,
        title: null,
        completedAt: null,
      };
      const secretAt = DateTime.subtract(now, { minutes: 1 });
      const handoffAt = DateTime.add(now, { minutes: 1 });
      yield* store.apply({
        id: EventId.make("event:waiting-secret"),
        type: "turn-item.updated",
        threadId,
        runId,
        occurredAt: secretAt,
        payload: {
          ...common,
          id: TurnItemId.make("waiting-secret"),
          ordinal: 1,
          startedAt: secretAt,
          updatedAt: secretAt,
          type: "secret_request",
          label: "Credential",
          reason: "Needed",
          secretStatus: "pending",
        },
      });
      const handoffId = TurnItemId.make("waiting-handoff");
      yield* store.apply({
        id: EventId.make("event:waiting-handoff"),
        type: "turn-item.updated",
        threadId,
        runId,
        occurredAt: handoffAt,
        payload: {
          ...common,
          id: handoffId,
          ordinal: 2,
          startedAt: handoffAt,
          updatedAt: handoffAt,
          type: "human_handoff",
          handoff: {
            handoffId,
            kind: "approval",
            title: "Approve",
            reason: "Needed",
            requestedBy: { threadId, providerInstanceId, path: "handoff.create" },
            target: { environmentId: EnvironmentId.make("test"), path: "example.approve" },
            dedupeKey: "test",
            state: "pending",
            expiresAt: null,
            createdAt: handoffAt,
            actor: { type: "agent", threadId },
          },
        },
      });
      const assertSelected = (expectedId: string) =>
        Effect.gen(function* () {
          const shell = (yield* store.getShellSnapshot()).threads.find(
            (entry) => entry.id === threadId,
          );
          const projection = yield* store.getThreadProjection(threadId);
          for (const candidate of [shell, ProjectionStore.threadShellFromProjection(projection)]) {
            assert.equal(candidate?.pendingRuntimeRequest?.id, expectedId);
            if (expectedId === handoffId)
              assert.isFalse(
                isSnoozed(candidate!, DateTime.toEpochMillis(DateTime.add(now, { minutes: 2 }))),
              );
          }
        });
      yield* assertSelected(handoffId);
      const latestSecretAt = DateTime.add(now, { minutes: 2 });
      yield* store.apply({
        id: EventId.make("event:waiting-secret-updated"),
        type: "turn-item.updated",
        threadId,
        runId,
        occurredAt: latestSecretAt,
        payload: {
          ...common,
          id: TurnItemId.make("waiting-secret"),
          ordinal: 1,
          startedAt: secretAt,
          updatedAt: latestSecretAt,
          type: "secret_request",
          label: "Credential",
          reason: "Needed",
          secretStatus: "pending",
        },
      });
      yield* assertSelected(handoffId);
      const fallbackAt = DateTime.add(now, { minutes: 3 });
      yield* store.apply({
        id: EventId.make("event:waiting-secret-without-start"),
        type: "turn-item.updated",
        threadId,
        runId,
        occurredAt: fallbackAt,
        payload: {
          ...common,
          id: TurnItemId.make("waiting-secret"),
          ordinal: 1,
          startedAt: null,
          updatedAt: fallbackAt,
          type: "secret_request",
          label: "Credential",
          reason: "Needed",
          secretStatus: "pending",
        },
      });
      yield* assertSelected("waiting-secret");
    }).pipe(Effect.provide(testLayer)),
);

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)(
  "%s: discovers settlement work with the same activity and background semantics as the shell",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const idle = yield* createThread("idle");
      const completed = yield* createThread("completed");
      yield* createRun(completed);
      for (const [name, overrides] of [
        ["archived", { archivedAt: old }],
        ["deleted", { deletedAt: old }],
        ["settled", { settledOverride: "settled" }],
        ["unsettled", { settledOverride: "active" }],
        ["pinned", { pinnedAt: old }],
        ["auto-settle-disabled", { autoSettleDisabledAt: old }],
      ] satisfies ReadonlyArray<readonly [string, Partial<OrchestrationV2AppThread>]>) {
        yield* createRun(yield* createThread(name, overrides));
      }
      for (const status of ["preparing", "starting", "running", "waiting"] as const) {
        yield* createRun(yield* createThread(status), status);
      }
      const queued = yield* createThread("queued");
      yield* createRun(queued, "queued");
      const blocked = yield* createThread("blocked");
      yield* store.apply({
        id: EventId.make("event:settlement:request"),
        type: "runtime-request.updated",
        threadId: blocked,
        occurredAt: old,
        payload: {
          id: RuntimeRequestId.make("request:settlement"),
          nodeId: NodeId.make("node:settlement"),
          providerTurnId: null,
          nativeRequestRef: null,
          kind: "user_input",
          status: "pending",
          responseCapability: { type: "not_resumable", reason: "Process stopped" },
          createdAt: old,
          resolvedAt: null,
        },
      });
      const recent = yield* createThread("recent-message");
      yield* createRun(recent);
      yield* store.apply({
        id: EventId.make("event:settlement:message"),
        type: "message.updated",
        threadId: recent,
        occurredAt: now,
        payload: {
          createdBy: "user",
          creationSource: "web",
          id: MessageId.make("message:settlement:recent"),
          threadId: recent,
          runId: null,
          nodeId: null,
          role: "user",
          text: "Next turn",
          attachments: [],
          streaming: false,
          createdAt: now,
          updatedAt: now,
        },
      });
      yield* createRun(
        yield* createThread("snoozed", {
          snoozedUntil: DateTime.add(now, { days: 1 }),
          snoozedAt: now,
        }),
      );
      const woke = yield* createThread("woke", {
        snoozedUntil: DateTime.add(now, { days: 1 }),
        snoozedAt: DateTime.subtract(old, { days: 1 }),
      });
      yield* createRun(woke, "failed");
      const background = yield* createThread("idle-background");
      yield* createItem(background, yield* createRun(background), "idle");
      const persistent = yield* createThread("persistent-monitor");
      yield* createItem(persistent, yield* createRun(persistent), "running", true);
      const rolledBack = yield* createThread("rolled-back-background");
      yield* createItem(rolledBack, yield* createRun(rolledBack, "rolled_back"), "running");
      yield* createRun(rolledBack, "completed", 2);
      const roster = yield* createThread("provider-roster");
      yield* createRun(roster);
      yield* store.apply({
        id: EventId.make("event:settlement:roster"),
        type: "provider-thread.updated",
        threadId: roster,
        occurredAt: old,
        payload: {
          id: ProviderThreadId.make("provider-thread:settlement"),
          appThreadId: roster,
          ownerNodeId: null,
          driver: ProviderDriverKind.make("codex"),
          providerInstanceId,
          providerSessionId: null,
          nativeThreadRef: null,
          nativeConversationHeadRef: null,
          status: "idle",
          firstRunOrdinal: null,
          lastRunOrdinal: null,
          handoffIds: [],
          forkedFrom: null,
          createdAt: old,
          updatedAt: old,
          pendingBackgroundTasks: [{ taskId: "running-task", kind: "subagent" }],
        },
      });
      const candidates = yield* store.getSettlementCandidates();
      const shell = yield* store.getShellSnapshot({ location: "active" });
      const eligible = candidates.filter((thread) =>
        isAutoSettlementCandidate(thread, DateTime.toEpochMillis(now)),
      );
      assert.deepEqual(
        new Set(eligible.map((thread) => thread.id)),
        new Set([idle, completed, queued, woke, background, persistent, rolledBack]),
      );
      assert.deepEqual(
        new Set(eligible.map((thread) => thread.id)),
        new Set(
          shell.threads
            .filter((thread) => isAutoSettlementCandidate(thread, DateTime.toEpochMillis(now)))
            .map((thread) => thread.id),
        ),
      );
      for (const candidate of candidates) {
        const expected = shell.threads.find((thread) => thread.id === candidate.id)!;
        assert.deepEqual(candidate.pendingBackgroundTasks, expected.pendingBackgroundTasks);
        const settings = {
          pullRequest: null,
          nowMs: DateTime.toEpochMillis(now),
          autoSettleAfterDays: 7,
          autoSettleOnMerge: false,
        };
        assert.deepEqual(
          resolveAutoSettlementAt({ ...settings, thread: candidate }),
          resolveAutoSettlementAt({
            ...settings,
            thread: {
              ...expected,
              latestResumingMessageAt: candidate.latestResumingMessageAt,
            },
          }),
        );
      }
      assert.equal(
        DateTime.formatIso((yield* store.getThread(completed)).createdAt),
        DateTime.formatIso(old),
      );
      assert.equal(
        (yield* store.getThread(ThreadId.make("missing")).pipe(Effect.flip))._tag,
        "ProjectionStoreThreadNotFoundError",
      );
    }).pipe(Effect.provide(testLayer)),
);

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)(
  "%s: the resuming message time counts MCP sends and ignores agent notifications",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const threadId = yield* createThread("agent-woken");
      yield* createRun(threadId);
      const message = (
        id: string,
        createdBy: "user" | "agent",
        creationSource: "web" | "mcp" | "provider",
        at: DateTime.Utc,
      ) =>
        store.apply({
          id: EventId.make(`event:settlement:${id}`),
          type: "message.updated",
          threadId,
          occurredAt: at,
          payload: {
            createdBy,
            creationSource,
            id: MessageId.make(`message:settlement:${id}`),
            threadId,
            runId: null,
            nodeId: null,
            role: "user",
            text: id,
            attachments: [],
            streaming: false,
            createdAt: at,
            updatedAt: at,
          },
        });
      const written = DateTime.subtract(now, { hours: 2 });
      const sent = DateTime.subtract(now, { hours: 1 });
      yield* message("written", "user", "web", written);
      yield* message("sent", "agent", "mcp", sent);
      yield* message("notification", "agent", "provider", now);

      const [candidate] = yield* store.getSettlementCandidates(threadId);
      assert.isDefined(candidate);
      assert.equal(DateTime.formatIso(candidate.latestUserMessageAt!), DateTime.formatIso(now));
      assert.equal(
        DateTime.formatIso(candidate.latestResumingMessageAt!),
        DateTime.formatIso(sent),
      );
      const shellThread = (yield* store.getShellSnapshot()).threads.find(
        (thread) => thread.id === threadId,
      );
      assert.equal(
        DateTime.formatIso(shellThread!.latestUserAuthoredMessageAt!),
        DateTime.formatIso(written),
      );
    }).pipe(Effect.provide(testLayer)),
);

const pullRequestLink = (number: number) => ({
  host: "github.com",
  repository: "owner/repository",
  number,
  url: `https://github.com/owner/repository/pull/${number}`,
  source: "manual" as const,
  linkedAt: DateTime.formatIso(old),
  snapshot: null,
  stack: null,
});

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)(
  "%s: pull request pages neither skip nor repeat threads updated between pages",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const expected = yield* Effect.forEach(
        Array.from({ length: 405 }, (_, index) => index),
        (index) =>
          createThread(String(index).padStart(3, "0"), {
            pullRequests: [pullRequestLink(index + 1)],
          }),
      );
      const first = yield* store.getThreadsWithPullRequests(undefined, { cursor: null });
      assert.lengthOf(first, 200);
      yield* createThread("000", { updatedAt: now, pullRequests: [pullRequestLink(1)] });
      yield* createThread("300", {
        updatedAt: DateTime.subtract(old, { days: 1 }),
        pullRequests: [pullRequestLink(301)],
      });
      const lastFirst = first.at(-1)!;
      const second = yield* store.getThreadsWithPullRequests(undefined, {
        cursor: { threadId: lastFirst.id },
      });
      assert.lengthOf(second, 200);
      const lastSecond = second.at(-1)!;
      const third = yield* store.getThreadsWithPullRequests(undefined, {
        cursor: { threadId: lastSecond.id },
      });
      assert.deepEqual(
        [...first, ...second, ...third].map((thread) => thread.id),
        expected,
      );
    }).pipe(Effect.provide(testLayer)),
);

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)(
  "%s: lists only active threads with pull request links, oldest first",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      yield* createThread("no-links");
      yield* createThread("empty-links", { pullRequests: [] });
      yield* createThread("archived-link", {
        archivedAt: old,
        pullRequests: [pullRequestLink(1)],
      });
      const settled = yield* createThread("settled-link", {
        settledOverride: "settled",
        settledAt: old,
        updatedAt: DateTime.subtract(now, { days: 12 }),
        pullRequests: [pullRequestLink(2)],
      });
      const open = yield* createThread("open-link", {
        pullRequests: [pullRequestLink(3), pullRequestLink(4)],
      });

      const threads = yield* store.getThreadsWithPullRequests();
      assert.deepEqual(
        threads.map((thread) => [thread.id, thread.settledOverride, thread.pullRequests?.length]),
        [
          [settled, "settled", 1],
          [open, null, 2],
        ],
      );
      assert.deepEqual(
        (yield* store.getThreadsWithPullRequests(open)).map((thread) => thread.id),
        [open],
      );
    }).pipe(Effect.provide(testLayer)),
);

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)("%s: an unsettled-only shell read skips settled threads", ([, testLayer]) =>
  Effect.gen(function* () {
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const open = yield* createThread("unsettled-open");
    const reopened = yield* createThread("unsettled-reopened", { settledOverride: "active" });
    yield* createThread("unsettled-manual", { settledOverride: "settled", settledAt: old });
    yield* createThread("unsettled-auto", { settledAt: old });
    yield* createThread("unsettled-archived", { archivedAt: old });

    const shell = yield* store.getShellSnapshot({ location: "active", unsettledOnly: true });
    assert.deepEqual(new Set(shell.threads.map((thread) => thread.id)), new Set([open, reopened]));
    assert.equal(shell.archivedThreads.length, 0);
    const all = yield* store.getShellSnapshot({ location: "active" });
    assert.equal(all.threads.length, 4);
  }).pipe(Effect.provide(testLayer)),
);

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)(
  "%s: a waiting approval handoff makes the thread shell report a pending approval",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const threadId = yield* createThread("approval-handoff");
      const runId = yield* createRun(threadId, "running");
      const handoffId = TurnItemId.make("waiting-approval");
      const title = `Join pen-lidge to the hub ${"x".repeat(300)}`;
      yield* store.apply({
        id: EventId.make("event:waiting-approval"),
        type: "turn-item.updated",
        threadId,
        runId,
        occurredAt: now,
        payload: {
          threadId,
          runId,
          nodeId: NodeId.make("node:waiting-approval"),
          providerThreadId: null,
          providerTurnId: null,
          nativeItemRef: null,
          parentItemId: null,
          status: "waiting",
          title: null,
          completedAt: null,
          id: handoffId,
          ordinal: 1,
          startedAt: now,
          updatedAt: now,
          type: "human_handoff",
          handoff: {
            handoffId,
            kind: "approval",
            title,
            reason: "Its model requests will go through this Mac.",
            requestedBy: { threadId, providerInstanceId, path: "hub.device_join" },
            target: { environmentId: EnvironmentId.make("test"), path: "hub.device_join" },
            dedupeKey: "test",
            state: "pending",
            expiresAt: null,
            createdAt: now,
            actor: { type: "agent", threadId },
          },
        },
      });
      const shell = (yield* store.getShellSnapshot()).threads.find(
        (entry) => entry.id === threadId,
      );
      const projection = yield* store.getThreadProjection(threadId);
      for (const candidate of [shell, ProjectionStore.threadShellFromProjection(projection)]) {
        assert.equal(candidate?.pendingRuntimeRequest?.id, String(handoffId));
        // Older clients keep reading user_input; the handoff field marks it as an approval.
        assert.equal(candidate?.pendingRuntimeRequest?.kind, "user_input");
        assert.deepEqual(candidate?.pendingRuntimeRequest?.handoff, {
          kind: "approval",
          title: title.slice(0, 160),
        });
      }
    }).pipe(Effect.provide(testLayer)),
);

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)(
  "%s: a provider-native subagent becomes a candidate once its parent is done, a task lane at once",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const parent = yield* createThread("subagent-parent");
      const lineage = {
        parentThreadId: parent,
        relationshipToParent: "subagent",
        rootThreadId: parent,
      } as const;
      const child = yield* createThread("subagent-child", { creationSource: "provider", lineage });
      const lane = yield* createThread("task-lane", { creationSource: "mcp", lineage });
      const ids = () =>
        store
          .getSettlementCandidates()
          .pipe(Effect.map((rows) => new Set(rows.map((row) => row.id))));
      assert.deepEqual(yield* ids(), new Set([parent, lane]));

      const parentThread = yield* store.getThread(parent);
      for (const [type, overrides] of [
        ["thread.settled", { settledOverride: "settled", settledAt: now }],
        ["thread.archived", { archivedAt: now }],
        ["thread.deleted", { deletedAt: now }],
      ] satisfies ReadonlyArray<
        readonly [
          "thread.settled" | "thread.archived" | "thread.deleted",
          Partial<OrchestrationV2AppThread>,
        ]
      >) {
        yield* store.apply({
          id: EventId.make(`event:settlement:subagent-parent:${type}`),
          type,
          threadId: parent,
          occurredAt: now,
          payload: { ...parentThread, ...overrides, updatedAt: now },
        });
        assert.deepEqual(yield* ids(), new Set([child, lane]));
      }
      const orphan = yield* createThread("orphan", {
        creationSource: "provider",
        lineage: { ...lineage, parentThreadId: ThreadId.make("missing-parent") },
      });
      assert.deepEqual(yield* ids(), new Set([child, lane, orphan]));
    }).pipe(Effect.provide(testLayer)),
);

it.effect.each([
  ["sql", layerSql],
  ["memory", ProjectionStore.layerMemory],
] as const)(
  "%s: the provider-native read returns only provider-native subagents, still after their parent",
  ([, testLayer]) =>
    Effect.gen(function* () {
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const parent = yield* createThread("native-only-parent");
      const lineage = {
        parentThreadId: parent,
        relationshipToParent: "subagent",
        rootThreadId: parent,
      } as const;
      const child = yield* createThread("native-only-child", {
        creationSource: "provider",
        lineage,
      });
      yield* createThread("native-only-lane", { creationSource: "mcp", lineage });
      yield* createThread("native-only-root", { creationSource: "provider" });
      const ids = () =>
        store
          .getSettlementCandidates(undefined, { providerNativeSubagentsOnly: true })
          .pipe(Effect.map((rows) => rows.map((row) => row.id)));
      assert.deepEqual(yield* ids(), []);

      const parentThread = yield* store.getThread(parent);
      yield* store.apply({
        id: EventId.make("event:settlement:native-only-parent:settled"),
        type: "thread.settled",
        threadId: parent,
        occurredAt: now,
        payload: { ...parentThread, settledOverride: "settled", settledAt: now, updatedAt: now },
      });
      assert.deepEqual(yield* ids(), [child]);
      assert.deepEqual(
        (yield* store.getSettlementCandidates(child, { providerNativeSubagentsOnly: true })).map(
          (row) => row.id,
        ),
        [child],
      );
    }).pipe(Effect.provide(testLayer)),
);
