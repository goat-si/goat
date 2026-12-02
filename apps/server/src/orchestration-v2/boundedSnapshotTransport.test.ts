import * as ShellSnapshotLoads from "./ShellSnapshotLoads.ts";
import { THREAD_HISTORY_PAGE_POLICY } from "./threadHistoryPaging.ts";
import { assert, describe, it } from "@effect/vitest";
import {
  AuthOrchestrationReadScope,
  AuthSessionId,
  CheckpointId,
  CheckpointRef,
  CheckpointScopeId,
  ContextHandoffId,
  EnvironmentAuthenticatedAuth,
  EnvironmentAuthenticatedPrincipal,
  EnvironmentHttpApi,
  EnvironmentId,
  EventId,
  MessageId,
  NodeId,
  ORCHESTRATION_PROTOCOL_HEADER,
  ORCHESTRATION_PROTOCOL_VERSION,
  OrchestrationV2ThreadBoundedSnapshot,
  OrchestrationV2ThreadHistoryPage,
  OrchestrationV2ThreadStreamItem,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  ProviderThreadId,
  RunId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2DomainEvent,
  type OrchestrationV2StoredEvent,
  type OrchestrationV2Subagent,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2TurnItem,
} from "@goat/contracts";
import { boundedSnapshotProjection } from "@goat/shared/orchestrationV2BoundedSnapshot";
import * as NodeHttpPlatform from "@effect/platform-node/NodeHttpPlatform";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as HttpApi from "effect/http-api/HttpApi";
import * as HttpApiBuilder from "effect/http-api/HttpApiBuilder";
import { Etag, HttpRouter } from "effect/http";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as OrchestrationEventStore from "../persistence/OrchestrationEventStore.ts";
import * as ProjectEnrichmentService from "../project/ProjectEnrichmentService.ts";
import { subscribeOrchestrationV2Thread } from "../ws.ts";
import * as OrchestrationHttp from "./http.ts";
import * as RuntimeIdentity from "../runtimeIdentity.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import * as ProjectStore from "./ProjectStore.ts";
import * as ThreadManagementService from "./ThreadManagementService.ts";

const decodeBounded = Schema.decodeUnknownSync(
  Schema.fromJsonString(Schema.toCodecJson(OrchestrationV2ThreadBoundedSnapshot)),
);
const decodeHistoryPage = Schema.decodeUnknownSync(
  Schema.fromJsonString(Schema.toCodecJson(OrchestrationV2ThreadHistoryPage)),
);
const decodeStreamItem = Schema.decodeUnknownSync(
  Schema.toCodecJson(OrchestrationV2ThreadStreamItem),
);
const encodeStreamItem = Schema.encodeSync(Schema.toCodecJson(OrchestrationV2ThreadStreamItem));

const provider = ProviderInstanceId.make("codex");
const modelSelection = { instanceId: provider, model: "gpt-5.4" };
const projectId = ProjectId.make("project:compact-transport");
const PARENT = ThreadId.make("thread:compact-transport:parent");
const FORK = ThreadId.make("thread:compact-transport:fork");
const LONG = ThreadId.make("thread:compact-transport:long");
const BODIES = ThreadId.make("thread:compact-transport:bodies");
const WORK = ThreadId.make("thread:compact-transport:work");
const COMPACT_AUTONOMOUS = ThreadId.make("thread:compact-transport:autonomous");
const parentRun = RunId.make("run:compact-transport:parent");
const longRun = RunId.make("run:compact-transport:long");
const bodiesRun = RunId.make("run:compact-transport:bodies");
const workRun = RunId.make("run:compact-transport:work");
const autonomousRun = RunId.make("run:compact-transport:autonomous");

const store = Layer.mergeAll(
  ProjectionStore.layer.pipe(Layer.provideMerge(SqlitePersistence.layerMemory)),
  SqlitePersistence.layerMemory,
);
const management = Layer.unwrap(
  Effect.gen(function* () {
    const projections = yield* ProjectionStore.ProjectionStoreV2;
    return Layer.mock(ThreadManagementService.ThreadManagementService)({
      ensureLegacyTranscript: () => Effect.void,
      getThreadSnapshot: (id) => projections.getThreadSnapshot(id).pipe(Effect.orDie),
      getThreadSnapshotWindow: (id, options) =>
        projections.getThreadSnapshotWindow(id, options).pipe(Effect.orDie),
      getThreadHistoryPage: (
        id,
        cursor,
        throughEntryId,
        conversationOnly,
        workMode,
        compactWindow,
      ) =>
        projections
          .getThreadHistoryPage(
            id,
            cursor,
            throughEntryId,
            conversationOnly,
            workMode,
            compactWindow,
          )
          .pipe(Effect.orDie),
      streamStoredEventsFrom: (input) =>
        input?.threadId === BODIES ? Stream.fromIterable(bodiesLiveTail()) : Stream.empty,
    });
  }),
);

class OrchestrationApi extends HttpApi.make("environment").add(
  EnvironmentHttpApi.groups.orchestration,
) {}
const auth = Layer.succeed(EnvironmentAuthenticatedAuth, (effect) =>
  effect.pipe(
    Effect.provideService(EnvironmentAuthenticatedPrincipal, {
      sessionId: AuthSessionId.make("compact-transport"),
      subject: "compact-transport",
      method: "browser-session-cookie",
      scopes: new Set([AuthOrchestrationReadScope]),
    }),
  ),
);

function threadCreated(id: ThreadId, at: DateTime.Utc, forkOf?: RunId): OrchestrationV2DomainEvent {
  return {
    id: EventId.make(`event:${id}:created`),
    type: "thread.created",
    threadId: id,
    occurredAt: at,
    payload: {
      createdBy: "user",
      creationSource: "web",
      id,
      projectId,
      title: String(id),
      providerInstanceId: provider,
      modelSelection,
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      activeProviderThreadId: null,
      lineage:
        forkOf === undefined
          ? { parentThreadId: null, relationshipToParent: null, rootThreadId: id }
          : { parentThreadId: PARENT, relationshipToParent: "fork", rootThreadId: PARENT },
      forkedFrom: forkOf === undefined ? null : { type: "run", threadId: PARENT, runId: forkOf },
      createdAt: at,
      updatedAt: at,
      archivedAt: null,
      settledOverride: null,
      settledAt: null,
      lastVisitedAt: null,
      deletedAt: null,
    },
  };
}

function runCreated(
  threadId: ThreadId,
  runId: RunId,
  at: DateTime.Utc,
): OrchestrationV2DomainEvent {
  const rootNodeId = NodeId.make(`node:${runId}`);
  return {
    id: EventId.make(`event:${runId}:created`),
    type: "run.created",
    threadId,
    runId,
    nodeId: rootNodeId,
    driver: ProviderDriverKind.make("codex"),
    occurredAt: at,
    payload: {
      id: runId,
      threadId,
      ordinal: 1,
      providerInstanceId: provider,
      modelSelection,
      providerThreadId: null,
      userMessageId: MessageId.make(`message:${runId}`),
      rootNodeId,
      activeAttemptId: null,
      status: "completed",
      requestedAt: at,
      startedAt: at,
      completedAt: at,
      checkpointId: null,
      contextHandoffId: null,
    },
  };
}

function itemUpdated(
  threadId: ThreadId,
  runId: RunId | null,
  key: string,
  ordinal: number,
  at: DateTime.Utc,
  type:
    | "command_execution"
    | "run_interrupt_request"
    | "run_interrupt_result" = "command_execution",
): OrchestrationV2DomainEvent {
  const base = {
    id: TurnItemId.make(`turn-item:${threadId}:${key}`),
    threadId,
    runId,
    nodeId: null,
    providerThreadId: null,
    providerTurnId: null,
    nativeItemRef: null,
    parentItemId: null,
    ordinal,
    status: "completed" as const,
    title: key,
    startedAt: at,
    completedAt: at,
    updatedAt: at,
  };
  const payload: OrchestrationV2TurnItem =
    type === "command_execution"
      ? { ...base, type, input: `echo ${key}`, output: `output ${key}`, exitCode: 0 }
      : { ...base, type, message: key };
  return {
    id: EventId.make(`event:${threadId}:${key}`),
    type: "turn-item.updated",
    threadId,
    ...(runId === null ? {} : { runId }),
    occurredAt: at,
    payload,
  };
}

// A conversation turn whose records (message, checkpoint, subagent) repeat in its turn items.
function bodiesEvents(at: DateTime.Utc): OrchestrationV2DomainEvent[] {
  const event = (key: string, rest: Pick<OrchestrationV2DomainEvent, "type" | "payload">) =>
    ({
      id: EventId.make(`event:${BODIES}:${key}`),
      threadId: BODIES,
      runId: bodiesRun,
      occurredAt: at,
      ...rest,
    }) as OrchestrationV2DomainEvent;
  const item = (key: string, ordinal: number, fields: object) =>
    event(`${key}-item`, {
      type: "turn-item.updated",
      payload: {
        id: TurnItemId.make(`turn-item:${BODIES}:${key}`),
        threadId: BODIES,
        runId: bodiesRun,
        nodeId: null,
        providerThreadId: null,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal,
        status: "completed",
        title: null,
        startedAt: at,
        completedAt: at,
        updatedAt: at,
        ...fields,
      } as OrchestrationV2TurnItem,
    });
  const message = (key: string, role: "user" | "assistant", text: string) =>
    event(`${key}-message`, {
      type: "message.updated",
      payload: {
        id: MessageId.make(`message:${key === "prompt" ? bodiesRun : `${BODIES}:${key}`}`),
        threadId: BODIES,
        runId: bodiesRun,
        nodeId: null,
        role,
        text,
        attachments: [],
        streaming: false,
        createdBy: role === "user" ? "user" : "agent",
        creationSource: role === "user" ? "web" : "provider",
        createdAt: at,
        updatedAt: at,
      },
    });
  const files = [{ path: "src/index.ts", kind: "modified", additions: 4, deletions: 2 }];
  return [
    threadCreated(BODIES, at),
    runCreated(BODIES, bodiesRun, at),
    message("prompt", "user", "Please fix the build."),
    item("prompt", 1, {
      type: "user_message",
      messageId: MessageId.make(`message:${bodiesRun}`),
      inputIntent: "turn_start",
      text: "Please fix the build.",
      attachments: [],
      createdBy: "user",
      creationSource: "web",
    }),
    event("task-record", { type: "subagent.updated", payload: bodiesSubagent(at) }),
    item("task", 2, {
      type: "subagent",
      subagentId: bodiesSubagent(at).id,
      origin: "app_owned",
      driver: "codex",
      providerInstanceId: provider,
      childThreadId: null,
      prompt: bodiesSubagent(at).prompt,
      result: bodiesSubagent(at).result,
    }),
    message("reply", "assistant", "Fixed the import."),
    item("reply", 3, {
      type: "assistant_message",
      messageId: MessageId.make(`message:${BODIES}:reply`),
      text: "Fixed the import.",
      streaming: false,
    }),
    event("checkpoint-record", {
      type: "checkpoint.captured",
      payload: {
        id: CheckpointId.make(`checkpoint:${BODIES}`),
        threadId: BODIES,
        scopeId: CheckpointScopeId.make(`scope:${BODIES}`),
        runId: bodiesRun,
        nodeId: NodeId.make(`node:${bodiesRun}`),
        parentCheckpointId: null,
        ordinalWithinScope: 1,
        appRunOrdinal: 1,
        ref: CheckpointRef.make(`refs/t3/${BODIES}`),
        status: "ready",
        files,
        capturedAt: at,
      },
    }),
    item("checkpoint", 4, {
      type: "checkpoint",
      checkpointId: CheckpointId.make(`checkpoint:${BODIES}`),
      scopeId: CheckpointScopeId.make(`scope:${BODIES}`),
      files,
    }),
  ];
}

function bodiesSubagent(at: DateTime.Utc): OrchestrationV2Subagent {
  return {
    id: NodeId.make(`node:${BODIES}:task`),
    threadId: BODIES,
    runId: bodiesRun,
    parentNodeId: NodeId.make(`node:${bodiesRun}`),
    origin: "app_owned",
    createdBy: "agent",
    driver: ProviderDriverKind.make("codex"),
    providerInstanceId: provider,
    providerThreadId: null,
    childThreadId: null,
    nativeTaskRef: null,
    prompt: "Find the failing import.",
    title: null,
    model: null,
    status: "completed",
    result: "It was src/index.ts.",
    startedAt: at,
    completedAt: at,
    updatedAt: at,
  };
}

// Live after the snapshot: a reply pair, then a subagent update that repeats its prompt.
function bodiesLiveTail(): OrchestrationV2StoredEvent[] {
  const at = DateTime.makeUnsafe("2026-10-01T00:00:00.000Z");
  const [reply, replyItem] = bodiesEvents(at).filter((event) =>
    String(event.id).includes(":reply-"),
  );
  return [
    reply!,
    replyItem!,
    {
      id: EventId.make(`event:${BODIES}:task-progress`),
      type: "subagent.updated",
      threadId: BODIES,
      runId: bodiesRun,
      occurredAt: at,
      payload: { ...bodiesSubagent(at), progress: "Checked the build." },
    } as OrchestrationV2DomainEvent,
  ].map((event, index) => ({ sequence: 1_000 + index, commandId: null, event }));
}

// One finished turn with more completed commands than a client shows inline.
function workEvents(at: DateTime.Utc): OrchestrationV2DomainEvent[] {
  const prompt = {
    id: EventId.make(`event:${WORK}:prompt`),
    type: "turn-item.updated",
    threadId: WORK,
    runId: workRun,
    occurredAt: at,
    payload: {
      id: TurnItemId.make(`turn-item:${WORK}:prompt`),
      threadId: WORK,
      runId: workRun,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 1,
      status: "completed",
      title: null,
      startedAt: at,
      completedAt: at,
      updatedAt: at,
      type: "user_message",
      messageId: MessageId.make(`message:${workRun}`),
      inputIntent: "turn_start",
      text: "Run the checks.",
      attachments: [],
      createdBy: "user",
      creationSource: "web",
    },
  } as OrchestrationV2DomainEvent;
  return [
    threadCreated(WORK, at),
    runCreated(WORK, workRun, at),
    prompt,
    ...Array.from({ length: 160 }, (_, index) =>
      itemUpdated(WORK, workRun, `work-${index}`, index + 2, at),
    ),
  ];
}

function autonomousWorkEvents(at: DateTime.Utc): OrchestrationV2DomainEvent[] {
  const providerThreadId = ProviderThreadId.make(`provider-thread:${COMPACT_AUTONOMOUS}`);
  const prompt = {
    id: EventId.make(`event:${COMPACT_AUTONOMOUS}:prompt`),
    type: "turn-item.updated",
    threadId: COMPACT_AUTONOMOUS,
    runId: autonomousRun,
    occurredAt: at,
    payload: {
      id: TurnItemId.make(`turn-item:${COMPACT_AUTONOMOUS}:prompt`),
      threadId: COMPACT_AUTONOMOUS,
      runId: autonomousRun,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 1,
      status: "completed",
      title: null,
      startedAt: at,
      completedAt: at,
      updatedAt: at,
      type: "user_message",
      messageId: MessageId.make(`message:${autonomousRun}`),
      inputIntent: "turn_start",
      text: "Autonomous coordinator step",
      attachments: [],
      createdBy: "agent",
      creationSource: "provider",
    },
  } as OrchestrationV2DomainEvent;
  const handoffs: OrchestrationV2DomainEvent[] = Array.from({ length: 10 }, (_, index) => ({
    id: EventId.make(`event:${COMPACT_AUTONOMOUS}:handoff:${index}`),
    type: "context-handoff.updated",
    threadId: COMPACT_AUTONOMOUS,
    occurredAt: at,
    payload: {
      id: ContextHandoffId.make(`handoff:${COMPACT_AUTONOMOUS}:${index}`),
      threadId: COMPACT_AUTONOMOUS,
      targetRunId: autonomousRun,
      fromProviderThreadIds: [providerThreadId],
      toProviderThreadId: providerThreadId,
      coveredRunOrdinals: { from: 1, to: index + 1 },
      strategy: "full_thread_summary",
      status: "ready",
      summaryMessageId: null,
      summaryText: `Summary ${index}`,
      createdByProviderInstanceId: provider,
      createdAt: at,
      updatedAt: at,
    },
  }));
  return [
    threadCreated(COMPACT_AUTONOMOUS, at),
    runCreated(COMPACT_AUTONOMOUS, autonomousRun, at),
    ...handoffs,
    prompt,
    ...Array.from({ length: 20 }, (_, index) =>
      itemUpdated(COMPACT_AUTONOMOUS, autonomousRun, `auto-work-${index}`, index + 2, at),
    ),
  ];
}

const seed = Effect.gen(function* () {
  const projections = yield* ProjectionStore.ProjectionStoreV2;
  const at = yield* DateTime.now;
  const events: OrchestrationV2DomainEvent[] = [
    threadCreated(PARENT, at),
    runCreated(PARENT, parentRun, at),
    ...[1, 2, 3].map((n) => itemUpdated(PARENT, parentRun, `parent-${n}`, n, at)),
    threadCreated(FORK, at, parentRun),
    ...[1, 2, 3, 4].map((n) => itemUpdated(FORK, null, `fork-${n}`, n, at)),
    threadCreated(LONG, at),
    runCreated(LONG, longRun, at),
    itemUpdated(LONG, longRun, "request", 1, at, "run_interrupt_request"),
    ...Array.from({ length: 90 }, (_, index) =>
      itemUpdated(LONG, longRun, `tool-${index}`, index + 2, at),
    ),
    itemUpdated(LONG, longRun, "result", 92, at, "run_interrupt_result"),
    ...bodiesEvents(at),
    ...workEvents(at),
    ...autonomousWorkEvents(at),
  ];
  for (const event of events) yield* projections.apply(event);
});

const TestLayer = Layer.mergeAll(
  management,
  Layer.succeed(ServerEnvironment.ServerEnvironmentIdentity, {
    getEnvironmentId: Effect.succeed(EnvironmentId.make("compact-transport")),
  }),
  Layer.effectDiscard(seed),
  Layer.mock(OrchestrationEventStore.OrchestrationEventStore)({}),
  Layer.mock(ProjectStore.ProjectStoreV2)({}),
  Layer.mock(ProjectEnrichmentService.ProjectEnrichmentService)({}),
).pipe(Layer.provideMerge(store));

const withHttp = <A>(use: (get: (path: string) => Promise<Response>) => Promise<A>) =>
  Effect.gen(function* () {
    const context = yield* Effect.context<Layer.Success<typeof TestLayer>>();
    const appLayer = HttpApiBuilder.layer(OrchestrationApi).pipe(
      Layer.provide(OrchestrationHttp.layer),
      Layer.provide(
        Layer.succeed(RuntimeIdentity.RuntimeIdentity, { instanceId: "serving-instance" }),
      ),
      Layer.provide(ShellSnapshotLoads.layer),
      Layer.provide(auth),
      Layer.provide(Layer.succeedContext(context)),
      Layer.provide(NodeHttpPlatform.layer),
      Layer.provide(Etag.layerWeak),
      Layer.provide(NodeServices.layer),
    );
    return yield* Effect.acquireUseRelease(
      Effect.sync(() => HttpRouter.toWebHandler(appLayer, { disableLogger: true })),
      ({ handler }) =>
        Effect.promise(() =>
          use((path) =>
            handler(
              new Request(`http://environment.test${path}`, {
                headers: {
                  [ORCHESTRATION_PROTOCOL_HEADER]: String(ORCHESTRATION_PROTOCOL_VERSION),
                },
              }),
            ),
          ),
        ),
      ({ dispose }) => Effect.promise(() => dispose()),
    );
  });

const firstSnapshot = (input: Parameters<typeof subscribeOrchestrationV2Thread>[0]) =>
  subscribeOrchestrationV2Thread(input).pipe(
    Effect.flatMap((stream) => Stream.runHead(stream)),
    Effect.map((head) => {
      if (head._tag !== "Some" || head.value.kind !== "snapshot") throw new Error("No snapshot");
      const decoded = decodeStreamItem(JSON.parse(JSON.stringify(encodeStreamItem(head.value))));
      if (decoded.kind !== "snapshot") throw new Error("No snapshot");
      return { raw: head.value, decoded };
    }),
  );

function itemIds(projection: OrchestrationV2ThreadProjection): string[] {
  return projection.turnItems.map((item) => String(item.id));
}

it.layer(TestLayer)("compact bounded snapshot transport", (it) => {
  describe.each([
    ["fork", FORK],
    ["long run with a retained interrupt request", LONG],
  ])("%s", (_, threadId) => {
    it.effect("HTTP: legacy, ignored and opted-in requests restore to the same snapshot", () =>
      withHttp(async (get) => {
        const base = `/api/orchestration/threads/${encodeURIComponent(threadId)}/bounded`;
        const legacyBody = await (await get(base)).text();
        const ignoredBody = await (await get(`${base}?compactTurnItems=yes&unknown=1`)).text();
        const compactResponse = await get(`${base}?compactTurnItems=1`);
        assert.strictEqual(compactResponse.status, 200);
        const compactBody = await compactResponse.text();

        assert.notInclude(legacyBody, "turnItemsOmitLocalVisible");
        assert.strictEqual(ignoredBody, legacyBody);
        assert.isBelow(compactBody.length, legacyBody.length);

        const legacy = decodeBounded(legacyBody);
        const compact = decodeBounded(compactBody);
        assert.isTrue(compact.turnItemsOmitLocalVisible);
        const { turnItemsOmitLocalVisible: _marker, projection: _p, ...compactRest } = compact;
        const { projection: _legacyProjection, ...legacyRest } = legacy;
        assert.deepStrictEqual(compactRest, legacyRest);
        assert.deepStrictEqual(boundedSnapshotProjection(compact), legacy.projection);
        return { legacy, compact };
      }).pipe(
        Effect.tap(({ legacy }) =>
          Effect.sync(() => {
            if (threadId === FORK) {
              const visibility = legacy.projection.visibleTurnItems.map((row) => row.visibility);
              assert.deepStrictEqual(visibility, [
                "inherited",
                "inherited",
                "inherited",
                "synthetic",
                "local",
                "local",
                "local",
                "local",
              ]);
            } else {
              const ids = itemIds(legacy.projection);
              assert.isTrue(legacy.hasMoreHistory);
              assert.strictEqual(ids.at(-1), `turn-item:${LONG}:request`);
              assert.isFalse(
                legacy.projection.visibleTurnItems.some((row) => row.sourceItemId === ids.at(-1)),
              );
            }
          }),
        ),
      ),
    );

    it.effect("HTTP: the ID table is opt-in and decodes to the same snapshot", () =>
      withHttp(async (get) => {
        const base = `/api/orchestration/threads/${encodeURIComponent(threadId)}/bounded?compactTurnItems=1`;
        const plainBody = await (await get(base)).text();
        const tableBody = await (await get(`${base}&compactIds=1`)).text();
        const wire = JSON.parse(tableBody);

        assert.notProperty(JSON.parse(plainBody), "ids");
        assert.isArray(wire.ids);
        assert.isNumber(wire.projection.visibleTurnItems[0].item.id);
        assert.isNumber(wire.projection.thread.id);
        assert.isBelow(tableBody.length, plainBody.length);
        const decoded = decodeBounded(tableBody);
        assert.deepStrictEqual(decoded, decodeBounded(plainBody));

        // Only the long thread has older history to page.
        if (threadId !== LONG) return;
        assert.isNotNull(decoded.historyCursor);
        const history = `/api/orchestration/threads/${encodeURIComponent(threadId)}/history?cursor=${encodeURIComponent(decoded.historyCursor ?? "")}`;
        const plainPage = await (await get(history)).text();
        const tablePage = await (await get(`${history}&compactIds=1`)).text();
        assert.isArray(JSON.parse(tablePage).ids);
        const page = decodeHistoryPage(tablePage);
        assert.isAbove(page.items.length, 0);
        assert.deepStrictEqual(page, decodeHistoryPage(plainPage));
      }),
    );

    it.effect("WS: the ID table is opt-in and decodes to the same snapshot", () =>
      Effect.gen(function* () {
        const input = { threadId, acceptBoundedSnapshot: true, acceptCompactTurnItems: true };
        const plain = yield* firstSnapshot(input);
        const table = yield* firstSnapshot({ ...input, acceptCompactIds: true });

        assert.notProperty(encodeStreamItem(plain.raw), "ids");
        assert.property(encodeStreamItem(table.raw), "ids");
        assert.deepStrictEqual(table.decoded, plain.decoded);
      }),
    );

    it.effect("WS: bounded snapshots stay unchanged unless the client opts in", () =>
      Effect.gen(function* () {
        const legacy = yield* firstSnapshot({ threadId, acceptBoundedSnapshot: true });
        const compact = yield* firstSnapshot({
          threadId,
          acceptBoundedSnapshot: true,
          acceptCompactTurnItems: true,
        });
        const full = yield* firstSnapshot({ threadId, acceptCompactTurnItems: true });

        assert.isUndefined(legacy.decoded.turnItemsOmitLocalVisible);
        assert.isUndefined(full.decoded.turnItemsOmitLocalVisible);
        assert.isUndefined(full.decoded.historyCursor);
        assert.isTrue(compact.decoded.turnItemsOmitLocalVisible);
        assert.isBelow(
          compact.decoded.projection.turnItems.length,
          legacy.decoded.projection.turnItems.length,
        );
        assert.deepStrictEqual(
          boundedSnapshotProjection(compact.decoded),
          legacy.decoded.projection,
        );
        assert.deepStrictEqual(
          {
            ...compact.decoded,
            projection: legacy.decoded.projection,
            turnItemsOmitLocalVisible: undefined,
          },
          { ...legacy.decoded, turnItemsOmitLocalVisible: undefined },
        );
      }),
    );
  });

  describe("deferred work", () => {
    const thread = `/api/orchestration/threads/${encodeURIComponent(WORK)}`;

    it.effect("HTTP: only clients that ask for deferred work get a collapsed work group", () =>
      withHttp(async (get) => {
        const legacyBody = await (await get(`${thread}/bounded`)).text();
        assert.strictEqual(await (await get(`${thread}/bounded?deferWork=yes`)).text(), legacyBody);
        assert.notInclude(legacyBody, "deferredWork");
        assert.lengthOf(
          decodeBounded(legacyBody).projection.visibleTurnItems,
          THREAD_HISTORY_PAGE_POLICY.maxItems,
        );

        const deferred = decodeBounded(await (await get(`${thread}/bounded?deferWork=1`)).text());
        const anchors = deferred.projection.visibleTurnItems.filter(
          (row) => row.item.deferredWork !== undefined,
        );
        assert.lengthOf(anchors, 1);
        assert.lengthOf(deferred.projection.visibleTurnItems, 2);
        const anchor = anchors[0]!;
        assert.strictEqual(anchor.item.deferredWork?.itemCount, 160);
        // The client's compact encodings carry the same anchor.
        const compact = decodeBounded(
          await (
            await get(
              `${thread}/bounded?deferWork=1&compactTurnItems=1&dedupeBodies=1&compactIds=1`,
            )
          ).text(),
        );
        assert.deepStrictEqual(
          boundedSnapshotProjection(compact).visibleTurnItems.map((row) => row.item.deferredWork),
          deferred.projection.visibleTurnItems.map((row) => row.item.deferredWork),
        );

        const loaded = new Set<string>();
        let cursor: string | null = anchor.item.deferredWork?.cursor ?? null;
        for (let pages = 0; cursor !== null; pages += 1) {
          assert.isBelow(pages, 5);
          const page = decodeHistoryPage(
            await (
              await get(
                `${thread}/history?view=work&cursor=${encodeURIComponent(cursor)}&throughEntryId=${encodeURIComponent(anchor.sourceItemId)}`,
              )
            ).text(),
          );
          assert.isAtMost(page.items.length, THREAD_HISTORY_PAGE_POLICY.maxItems);
          for (const row of page.items) loaded.add(String(row.sourceItemId));
          cursor = page.nextCursor;
        }
        assert.strictEqual(loaded.size, 160);
      }),
    );

    it.effect("WS: only clients that ask for deferred work get a collapsed work group", () =>
      Effect.gen(function* () {
        const legacy = yield* firstSnapshot({ threadId: WORK, acceptBoundedSnapshot: true });
        const deferred = yield* firstSnapshot({
          threadId: WORK,
          acceptBoundedSnapshot: true,
          acceptDeferredWork: true,
        });

        assert.lengthOf(
          legacy.decoded.projection.visibleTurnItems,
          THREAD_HISTORY_PAGE_POLICY.maxItems,
        );
        assert.isFalse(
          legacy.decoded.projection.visibleTurnItems.some(
            (row) => row.item.deferredWork !== undefined,
          ),
        );
        assert.deepStrictEqual(
          deferred.decoded.projection.visibleTurnItems.map(
            (row) => row.item.deferredWork?.itemCount,
          ),
          [undefined, 160],
        );
      }),
    );
  });

  describe("deduped bodies", () => {
    const markers = ["textOmitted", "filesOmitted", "promptOmitted", "resultOmitted"];

    it.effect(
      "HTTP: opted-in snapshots blank repeated bodies and restore to the same snapshot",
      () =>
        withHttp(async (get) => {
          const base = `/api/orchestration/threads/${encodeURIComponent(BODIES)}/bounded`;
          const compactBody = await (await get(`${base}?compactTurnItems=1`)).text();
          const dedupedBody = await (await get(`${base}?compactTurnItems=1&dedupeBodies=1`)).text();

          for (const marker of markers) {
            assert.notInclude(compactBody, marker);
            assert.include(dedupedBody, marker);
          }
          assert.isBelow(dedupedBody.length, compactBody.length);
          assert.deepStrictEqual(
            boundedSnapshotProjection(decodeBounded(dedupedBody)),
            boundedSnapshotProjection(decodeBounded(compactBody)),
          );
          // The client sends both opt-ins: bodies restore after the ID table resolves.
          const tabledBody = await (
            await get(`${base}?compactTurnItems=1&dedupeBodies=1&compactIds=1`)
          ).text();
          assert.property(JSON.parse(tabledBody), "ids");
          assert.deepStrictEqual(
            boundedSnapshotProjection(decodeBounded(tabledBody)),
            boundedSnapshotProjection(decodeBounded(compactBody)),
          );
        }),
    );

    it.effect(
      "WS: bounded and full snapshots restore, and the live tail sends each body once",
      () =>
        Effect.gen(function* () {
          const subscribe = (
            input: Partial<Parameters<typeof subscribeOrchestrationV2Thread>[0]>,
          ) =>
            subscribeOrchestrationV2Thread({ threadId: BODIES, ...input }).pipe(
              Effect.flatMap(Stream.runCollect),
              Effect.map((items) =>
                Array.from(items, (item) =>
                  decodeStreamItem(JSON.parse(JSON.stringify(encodeStreamItem(item)))),
                ),
              ),
            );
          const bounded = { acceptBoundedSnapshot: true, acceptCompactTurnItems: true };
          for (const mode of [bounded, {}]) {
            const [plainSnapshot, ...plainTail] = yield* subscribe(mode);
            const [dedupedSnapshot, ...dedupedTail] = yield* subscribe({
              ...mode,
              acceptDedupedBodies: true,
            });
            if (plainSnapshot?.kind !== "snapshot" || dedupedSnapshot?.kind !== "snapshot") {
              throw new Error("No snapshot");
            }
            assert.deepStrictEqual(
              boundedSnapshotProjection(dedupedSnapshot),
              boundedSnapshotProjection(plainSnapshot),
            );
            const payloads = (tail: typeof plainTail) =>
              tail.map((item) => (item.kind === "event" ? item.event.payload : null));
            const [reply, replyItem, progress] = payloads(plainTail);
            assert.deepStrictEqual(payloads(dedupedTail), [
              reply,
              { ...replyItem, text: "", textOmitted: true },
              // The snapshot delivered this subagent's record, so its unchanged bodies repeat.
              { ...progress, prompt: "", promptOmitted: true, result: null, resultOmitted: true },
            ]);
          }
        }),
    );

    it.effect(
      "HTTP + WS: compactWindow bounds mobile tail snapshots to fewer turns while preserving older cursor paging",
      () =>
        Effect.gen(function* () {
          const base = `/api/orchestration/threads/${encodeURIComponent(LONG)}/bounded`;
          let compactCount = 0;
          yield* withHttp(async (get) => {
            const fullBounded = decodeBounded(
              await (await get(`${base}?compactTurnItems=1&dedupeBodies=1`)).text(),
            );
            const compactBounded = decodeBounded(
              await (await get(`${base}?compactTurnItems=1&dedupeBodies=1&compactWindow=1`)).text(),
            );
            assert.isTrue(compactBounded.hasMoreHistory);
            assert.isNotNull(compactBounded.historyCursor);
            assert.isBelow(
              compactBounded.projection.visibleTurnItems.length,
              fullBounded.projection.visibleTurnItems.length,
            );
            compactCount = compactBounded.projection.visibleTurnItems.length;

            const historyPage = decodeHistoryPage(
              await (
                await get(
                  `/api/orchestration/threads/${encodeURIComponent(LONG)}/history?cursor=${encodeURIComponent(compactBounded.historyCursor!)}&compactWindow=1`,
                )
              ).text(),
            );
            assert.isAbove(historyPage.items.length, 0);
          });

          const wsItems = yield* subscribeOrchestrationV2Thread({
            threadId: LONG,
            acceptBoundedSnapshot: true,
            acceptCompactWindow: true,
            acceptCompactTurnItems: true,
            acceptDedupedBodies: true,
          }).pipe(
            Effect.flatMap(Stream.runCollect),
            Effect.map((items) =>
              Array.from(items, (item) =>
                decodeStreamItem(JSON.parse(JSON.stringify(encodeStreamItem(item)))),
              ),
            ),
          );
          const wsCompact = wsItems[0];
          if (wsCompact?.kind !== "snapshot") throw new Error("No WS snapshot");
          assert.isTrue(wsCompact.hasMoreHistory);
          assert.strictEqual(wsCompact.projection.visibleTurnItems.length, compactCount);
        }),
    );

    it.effect(
      "HTTP + WS: compactWindow lowers inlineWorkItemLimit to 12, defers autonomous agent-only turns, and caps ready contextHandoffs",
      () =>
        Effect.gen(function* () {
          const base = `/api/orchestration/threads/${encodeURIComponent(COMPACT_AUTONOMOUS)}`;
          yield* withHttp(async (get) => {
            // Desktop deferWork (limit 24) keeps all 20 completed commands inline, while capping ready handoffs to the newest one.
            const desktop = decodeBounded(
              await (await get(`${base}/bounded?deferWork=1&compactTurnItems=1`)).text(),
            );
            assert.lengthOf(desktop.projection.visibleTurnItems, 21);
            assert.isFalse(
              desktop.projection.visibleTurnItems.some(
                (row) => row.item.deferredWork !== undefined,
              ),
            );
            assert.deepStrictEqual(
              desktop.projection.contextHandoffs.map((handoff) => String(handoff.id)),
              [`handoff:${COMPACT_AUTONOMOUS}:9`],
            );

            // Compact mobile deferWork (limit 12) folds all 20 completed commands even when boundary.latest is null.
            const compact = decodeBounded(
              await (
                await get(`${base}/bounded?deferWork=1&compactWindow=1&compactTurnItems=1`)
              ).text(),
            );
            assert.lengthOf(compact.projection.visibleTurnItems, 2);
            const anchor = compact.projection.visibleTurnItems[1]!;
            assert.strictEqual(anchor.item.deferredWork?.itemCount, 20);
            assert.deepStrictEqual(
              compact.projection.contextHandoffs.map((handoff) => String(handoff.id)),
              [`handoff:${COMPACT_AUTONOMOUS}:9`],
            );

            // Work expansion cleanly returns all 20 deferred commands.
            const workPage = decodeHistoryPage(
              await (
                await get(
                  `${base}/history?view=work&cursor=${encodeURIComponent(anchor.item.deferredWork!.cursor)}&throughEntryId=${encodeURIComponent(anchor.sourceItemId)}`,
                )
              ).text(),
            );
            assert.lengthOf(workPage.items, 20);
            assert.isFalse(workPage.hasMoreHistory);
          });

          const wsCompact = yield* firstSnapshot({
            threadId: COMPACT_AUTONOMOUS,
            acceptBoundedSnapshot: true,
            acceptCompactWindow: true,
            acceptDeferredWork: true,
            acceptCompactTurnItems: true,
          });
          assert.lengthOf(wsCompact.decoded.projection.visibleTurnItems, 2);
          assert.strictEqual(
            wsCompact.decoded.projection.visibleTurnItems[1]?.item.deferredWork?.itemCount,
            20,
          );
          assert.deepStrictEqual(
            wsCompact.decoded.projection.contextHandoffs.map((handoff) => String(handoff.id)),
            [`handoff:${COMPACT_AUTONOMOUS}:9`],
          );
        }),
    );
  });
});
