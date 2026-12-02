import { assert, it } from "@effect/vitest";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { AgentScope } from "@goat/shared/AgentScope";
import {
  NodeId,
  type OrchestrationV2ExecutionNode,
  RunAttemptId,
  RunId,
  TurnItemId,
} from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as ServerConfig from "../config.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import * as ProviderInstanceRegistry from "../provider/ProviderInstanceRegistry.ts";
import * as EventSink from "./EventSink.ts";
import * as EventStore from "./EventStore.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import * as ProviderEventIngestor from "./ProviderEventIngestor.ts";
import * as StreamingCheckpointCoordinator from "./StreamingCheckpointCoordinator.ts";
import * as LiveOverlayFeed from "./LiveOverlayFeed.ts";
import * as ThreadCommandExecutor from "./ThreadCommandExecutor.ts";
import {
  CODEX_DRIVER,
  modelSelection,
  threadCreatedEvent,
} from "./ProviderEventIngestor.fixtures.ts";

const database = SqlitePersistence.layerMemory;
const stores = Layer.merge(EventStore.layer, ProjectionStore.layer).pipe(Layer.provide(database));
const sink = EventSink.layer.pipe(Layer.provide(Layer.mergeAll(stores, database)));
const git = GitVcsDriver.layer.pipe(
  Layer.provide(ServerConfig.layerTest(process.cwd(), { prefix: "stream-checkpoint-git-" })),
  Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
);

const instances = Layer.mock(ProviderInstanceRegistry.ProviderInstanceRegistry)({
  // @effect-diagnostics-next-line effectSucceedWithVoid:off -- No provider instance is registered in this fixture.
  getInstance: () => Effect.succeed(undefined),
});
const layerTest = Layer.mergeAll(
  database,
  stores,
  sink,
  IdAllocator.layer,
  ThreadCommandExecutor.layer,
  git,
  instances,
  ProviderEventIngestor.layer.pipe(
    Layer.provide(
      Layer.mergeAll(
        Layer.succeed(AgentScope, AgentScope.defaultValue()),
        instances,
        stores,
        sink,
        IdAllocator.layer,
        ThreadCommandExecutor.layer,
        git,
      ),
    ),
  ),
);

it.effect("checkpoints an active provider item after two seconds and before terminal state", () =>
  Effect.gen(function* () {
    const now = yield* DateTime.now;
    const sink = yield* EventSink.EventSinkV2;
    const events = yield* EventStore.EventStoreV2;
    const ingestor = yield* ProviderEventIngestor.ProviderEventIngestorV2;
    const feed = yield* LiveOverlayFeed.LiveOverlayFeed;
    const ids = yield* IdAllocator.IdAllocatorV2;
    const created = yield* threadCreatedEvent(now);
    const subscriber = yield* feed.subscribe(created.threadId);
    const runId = RunId.make("run:stream-checkpoint");
    const providerSessionId = yield* ids.allocate.providerSession({
      providerInstanceId: modelSelection.instanceId,
      threadId: created.threadId,
    });
    yield* sink.write({ events: [created] });
    const nodeId = NodeId.make("node:stream-checkpoint");
    const node: OrchestrationV2ExecutionNode = {
      id: nodeId,
      threadId: created.threadId,
      runId: null,
      parentNodeId: null,
      rootNodeId: nodeId,
      kind: "approval_request",
      status: "waiting",
      countsForRun: false,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: now,
      completedAt: null,
    };
    yield* sink.write({
      events: [
        {
          id: yield* ids.allocate.event({ threadId: created.threadId }),
          threadId: created.threadId,
          occurredAt: now,
          type: "node.updated",
          payload: node,
        },
      ],
    });
    const item = {
      type: "reasoning" as const,
      id: TurnItemId.make("item:stream-checkpoint"),
      threadId: created.threadId,
      runId,
      nodeId: null,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 1,
      status: "running" as const,
      title: null,
      startedAt: now,
      completedAt: null,
      updatedAt: now,
      text: "one",
      streaming: true,
    };
    const failed = yield* Deferred.make<void, ProviderEventIngestor.ProviderEventPublishError>();
    const ingest = (turnItem: typeof item) =>
      ingestor
        .ingestNormalized({
          providerSessionId,
          providerInstanceId: modelSelection.instanceId,
          threadId: created.threadId,
          runId,
          event: { type: "turn_item.updated", driver: CODEX_DRIVER, turnItem },
        })
        .pipe(
          Effect.provideService(StreamingCheckpointCoordinator.StreamingCheckpointOwner, failed),
        );
    yield* ingest(item);
    yield* ingest({ ...item, text: "two" });
    yield* ingest({ ...item, text: "three" });
    yield* ingestor
      .ingestNormalized({
        providerSessionId,
        providerInstanceId: modelSelection.instanceId,
        threadId: created.threadId,
        runId,
        event: { type: "node.updated", driver: CODEX_DRIVER, node },
      })
      .pipe(Effect.provideService(StreamingCheckpointCoordinator.StreamingCheckpointOwner, failed));
    const read = () =>
      events
        .read({ threadId: created.threadId, eventType: "turn-item.updated" })
        .pipe(Stream.runCollect);
    assert.equal(Array.from(yield* read()).length, 1);
    yield* TestClock.adjust("2 seconds");
    assert.equal(Array.from(yield* read()).length, 2);
    yield* ingest({ ...item, text: "four" });
    assert.deepEqual(
      yield* ingestor
        .ingestNormalized({
          providerSessionId,
          providerInstanceId: modelSelection.instanceId,
          threadId: created.threadId,
          runId,
          writeIfRunCurrent: {
            runId,
            activeAttemptId: RunAttemptId.make("attempt:missing"),
            expectedStatus: "running",
          },
          event: {
            type: "turn_item.updated",
            driver: CODEX_DRIVER,
            turnItem: { ...item, text: "guarded" },
          },
        })
        .pipe(
          Effect.provideService(StreamingCheckpointCoordinator.StreamingCheckpointOwner, failed),
        ),
      [],
    );
    assert.equal(Array.from(yield* read()).length, 3);
    yield* ingest({ ...item, text: "final", streaming: false });
    const saved = Array.from(yield* read());
    assert.deepEqual(
      saved.map(({ event }) =>
        event.type === "turn-item.updated" && event.payload.type === "reasoning"
          ? event.payload.text
          : null,
      ),
      ["one", "three", "four", "final"],
    );
    const other = { ...item, id: TurnItemId.make("item:stream-externally-updated"), ordinal: 2 };
    yield* ingest(other);
    yield* ingest({ ...other, text: "buffered" });
    assert.equal(Array.from(yield* read()).length, 5);
    yield* sink.write({
      events: [
        {
          id: yield* ids.allocate.event({ threadId: created.threadId }),
          threadId: created.threadId,
          runId,
          occurredAt: now,
          type: "turn-item.updated",
          payload: { ...other, text: "external", streaming: false },
        },
      ],
    });
    assert.instanceOf(
      yield* Effect.flip(ingest({ ...other, text: "stale after replacement" })),
      ProviderEventIngestor.ProviderEventPublishError,
    );
    assert.instanceOf(
      yield* Effect.flip(Deferred.await(failed)),
      ProviderEventIngestor.ProviderEventPublishError,
    );
    assert.deepEqual(yield* subscriber.takeAvailable, { kind: "live-overlay-reset" });
    const projection = yield* ProjectionStore.ProjectionStoreV2;
    const current = yield* projection.getTurnItem({ threadId: created.threadId, itemId: other.id });
    assert.equal(current?.type === "reasoning" ? current.text : null, "external");
  }).pipe(Effect.provide(layerTest.pipe(Layer.provideMerge(LiveOverlayFeed.layer)))),
);
