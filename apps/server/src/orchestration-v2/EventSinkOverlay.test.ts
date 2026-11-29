import { assert, it } from "@effect/vitest";
import { EventId, NodeId, RunId, TurnItemId } from "@goat/contracts";
import * as DateTime from "effect/DateTime";
import * as ConfigProvider from "effect/ConfigProvider";
import * as Deferred from "effect/Deferred";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as Tracer from "effect/Tracer";
import * as TestClock from "effect/testing/TestClock";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as CommandReceipts from "./CommandReceiptStore.ts";
import * as EffectOutbox from "./EffectOutbox.ts";
import * as EventSink from "./EventSink.ts";
import * as EventStore from "./EventStore.ts";
import * as LiveOverlayFeed from "./LiveOverlayFeed.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import { addRolledBackRecoveryCandidate } from "./ProjectionStore.testkit.ts";
import { StreamingCheckpointRevision } from "./StreamingCheckpointCoordinator.ts";

const layer = EventSink.layer.pipe(
  Layer.provideMerge(LiveOverlayFeed.layer),
  Layer.provideMerge(
    Layer.mergeAll(
      EventStore.layer,
      ProjectionStore.layer,
      CommandReceipts.layer,
      EffectOutbox.layer,
    ),
  ),
  Layer.provideMerge(SqlitePersistence.layerMemory),
);

it.effect("publishes a checkpoint revision only after its provider transaction commits", () =>
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const feed = yield* LiveOverlayFeed.LiveOverlayFeed;
    const threadId = yield* addRolledBackRecoveryCandidate("overlay-commit");
    const runId = (yield* store.getThreadProjection(threadId)).runs[0]!.id;
    const id = NodeId.make("node:overlay-commit");
    const node = {
      id,
      threadId,
      runId,
      parentNodeId: null,
      rootNodeId: id,
      kind: "root_turn" as const,
      status: "running" as const,
      countsForRun: true,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: null,
      completedAt: null,
    };
    const input = { threadId, runId, payload: { kind: "node" as const, node } };
    const subscriber = yield* feed.subscribe(threadId);
    const overlay = yield* feed.publish(input);
    const eventId = EventId.make("event:overlay-commit");
    const at = yield* DateTime.now;
    const stored = yield* sink.withProviderBatch(
      sink
        .write({
          events: [{ id: eventId, type: "node.updated", threadId, occurredAt: at, payload: node }],
        })
        .pipe(
          Effect.provideService(StreamingCheckpointRevision, {
            eventId,
            epoch: feed.epoch,
            revision: overlay.revision,
          }),
          Effect.tap((tentative) =>
            subscriber
              .checkpointFor(tentative[0]!.sequence)
              .pipe(Effect.tap((checkpoint) => Effect.sync(() => assert.isUndefined(checkpoint)))),
          ),
        ),
    );
    assert.deepStrictEqual(yield* subscriber.checkpointFor(stored[0]!.sequence), {
      epoch: feed.epoch,
      revision: overlay.revision,
    });
    assert.isUndefined(yield* subscriber.takeAvailable);
    const newer = yield* feed.publish(input);
    const rollbackId = EventId.make("event:overlay-rollback");
    let tentativeSequence = 0;
    const rolledBack = yield* sink
      .withProviderBatch(
        sink
          .write({
            events: [
              { id: rollbackId, type: "node.updated", threadId, occurredAt: at, payload: node },
            ],
          })
          .pipe(
            Effect.provideService(StreamingCheckpointRevision, {
              eventId: rollbackId,
              epoch: feed.epoch,
              revision: newer.revision,
            }),
            Effect.tap((tentative) =>
              Effect.sync(() => {
                tentativeSequence = tentative[0]!.sequence;
              }),
            ),
            Effect.andThen(Effect.fail("rollback")),
          ),
      )
      .pipe(Effect.exit);
    assert.isTrue(Exit.isFailure(rolledBack));
    assert.isUndefined(yield* subscriber.checkpointFor(tentativeSequence));
    assert.deepStrictEqual(yield* subscriber.takeAvailable, newer);
  }).pipe(Effect.scoped, Effect.provide(layer)),
);

it.effect(
  "discards checkpoint publication from a rolled-back savepoint while committing a sibling",
  () => {
    const batchWidths: number[] = [];
    const tracer = Tracer.make({
      span(options) {
        const span = new Tracer.NativeSpan(options);
        const end = span.end.bind(span);
        span.end = (time, exit) => {
          end(time, exit);
          if (span.name === "orchestrationV2.ProviderCommitBatch.flush" && Exit.isSuccess(exit)) {
            batchWidths.push(Number(span.attributes.get("orchestration_v2.work_item_count")));
          }
        };
        return span;
      },
    });
    return Effect.gen(function* () {
      const sink = yield* EventSink.EventSinkV2;
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const feed = yield* LiveOverlayFeed.LiveOverlayFeed;
      const inputs = yield* Effect.forEach([0, 1], () => Queue.unbounded<{ type: string }>());
      const pulled = yield* Deferred.make<void>();
      let arrivals = 0;
      const setup = yield* Effect.forEach([0, 1], (index) =>
        Effect.gen(function* () {
          const threadId = yield* addRolledBackRecoveryCandidate(`overlay-savepoint-${index}`);
          const runId = (yield* store.getThreadProjection(threadId)).runs[0]!.id;
          const id = NodeId.make(`node:overlay-savepoint:${index}`);
          const node = {
            id,
            threadId,
            runId,
            parentNodeId: null,
            rootNodeId: id,
            kind: "root_turn" as const,
            status: "running" as const,
            countsForRun: true,
            providerThreadId: null,
            providerTurnId: null,
            nativeItemRef: null,
            runtimeRequestId: null,
            checkpointScopeId: null,
            startedAt: null,
            completedAt: null,
          };
          const input = { threadId, runId, payload: { kind: "node" as const, node } };
          const subscriber = yield* feed.subscribe(threadId);
          const overlay = yield* feed.publish(input);
          return { threadId, node, overlay, subscriber };
        }),
      );
      const at = yield* DateTime.now;
      const sequences = [0, 0];
      const consumers = yield* Effect.forEach(inputs, (queue, index) =>
        sink
          .consumeProviderEvents(
            Stream.fromQueue(queue).pipe(
              Stream.tap(() =>
                ++arrivals === 2 ? Deferred.succeed(pulled, undefined) : Effect.void,
              ),
            ),
            () => {
              const fixture = setup[index]!;
              const eventId = EventId.make(`event:overlay-savepoint:${index}`);
              return sink
                .write({
                  events: [
                    {
                      id: eventId,
                      type: "node.updated",
                      threadId: fixture.threadId,
                      occurredAt: at,
                      payload: fixture.node,
                    },
                  ],
                })
                .pipe(
                  Effect.provideService(StreamingCheckpointRevision, {
                    eventId,
                    epoch: feed.epoch,
                    revision: fixture.overlay.revision,
                  }),
                  Effect.tap((stored) =>
                    Effect.sync(() => {
                      sequences[index] = stored[0]!.sequence;
                    }),
                  ),
                  Effect.andThen(index === 1 ? Effect.fail("rollback") : Effect.void),
                );
            },
            Effect.succeed(false),
            Effect.succeed(true),
          )
          .pipe(Effect.exit, Effect.forkScoped({ startImmediately: true })),
      );
      yield* Queue.offer(inputs[0]!, { type: "node.updated" });
      yield* Queue.offer(inputs[1]!, { type: "node.updated" });
      yield* Deferred.await(pulled);
      yield* TestClock.adjust(0);
      yield* sink.write({ events: [] });
      assert.isTrue(Exit.isFailure(yield* Fiber.join(consumers[1]!)));
      assert.include(batchWidths, 2);
      assert.deepStrictEqual(yield* setup[0]!.subscriber.checkpointFor(sequences[0]!), {
        epoch: feed.epoch,
        revision: setup[0]!.overlay.revision,
      });
      assert.isUndefined(yield* setup[1]!.subscriber.checkpointFor(sequences[1]!));
      assert.deepStrictEqual(yield* setup[1]!.subscriber.takeAvailable, setup[1]!.overlay);
    }).pipe(
      Effect.scoped,
      Effect.provide(Layer.fresh(layer)),
      Effect.withTracer(tracer),
      Effect.withTracerEnabled(true),
      Effect.provideService(
        ConfigProvider.ConfigProvider,
        ConfigProvider.fromUnknown({ GOAT_PROVIDER_COMMIT_BATCHING: true }),
      ),
    );
  },
);

it.effect("durable replacement clears an older overlay and gives subscribers its revision", () =>
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const feed = yield* LiveOverlayFeed.LiveOverlayFeed;
    const threadId = yield* addRolledBackRecoveryCandidate("overlay-terminal");
    const runId = (yield* store.getThreadProjection(threadId)).runs[0]!.id;
    const id = NodeId.make("node:overlay-terminal");
    const node = {
      id,
      threadId,
      runId,
      parentNodeId: null,
      rootNodeId: id,
      kind: "root_turn" as const,
      status: "running" as const,
      countsForRun: true,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: null,
      completedAt: null,
    };
    const subscriber = yield* feed.subscribe(threadId);
    const alreadyDelivered = yield* feed.subscribe(threadId);
    const overlay = yield* feed.publish({ threadId, runId, payload: { kind: "node", node } });
    assert.deepStrictEqual(yield* alreadyDelivered.take, overlay);
    const at = yield* DateTime.now;
    const stored = yield* sink.write({
      events: [
        {
          id: EventId.make("event:overlay-terminal"),
          type: "node.updated",
          threadId,
          occurredAt: at,
          payload: { ...node, status: "completed", completedAt: at },
        },
      ],
    });
    assert.deepStrictEqual(yield* subscriber.checkpointFor(stored[0]!.sequence), {
      epoch: feed.epoch,
      revision: overlay.revision,
    });
    assert.isUndefined(yield* subscriber.takeAvailable);
    assert.deepStrictEqual(yield* alreadyDelivered.checkpointFor(stored[0]!.sequence), {
      epoch: feed.epoch,
      revision: overlay.revision,
    });
    const later = yield* feed.subscribe(threadId);
    assert.isUndefined(yield* later.takeAvailable);
    const older = yield* feed.publish({ threadId, runId, payload: { kind: "node", node } });
    const replacement = yield* sink.write({
      events: [
        {
          id: EventId.make("event:overlay-replacement"),
          type: "node.updated",
          threadId,
          occurredAt: at,
          payload: node,
        },
      ],
    });
    const newer = yield* feed.publish({ threadId, runId, payload: { kind: "node", node } });
    assert.deepStrictEqual(yield* subscriber.checkpointFor(replacement[0]!.sequence), {
      epoch: feed.epoch,
      revision: older.revision,
    });
    assert.deepStrictEqual(yield* subscriber.takeAvailable, newer);
  }).pipe(Effect.scoped, Effect.provide(layer)),
);

it.effect("terminal run resets subscribers and clears its active overlays", () =>
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const feed = yield* LiveOverlayFeed.LiveOverlayFeed;
    const threadId = yield* addRolledBackRecoveryCandidate("overlay-run-terminal");
    const run = (yield* store.getThreadProjection(threadId)).runs[0]!;
    const id = NodeId.make("node:overlay-run-terminal");
    const node = {
      id,
      threadId,
      runId: run.id,
      parentNodeId: null,
      rootNodeId: id,
      kind: "root_turn" as const,
      status: "running" as const,
      countsForRun: true,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: null,
      completedAt: null,
    };
    const subscriber = yield* feed.subscribe(threadId);
    yield* feed.publish({ threadId, runId: run.id, payload: { kind: "node", node } });
    const at = yield* DateTime.now;
    yield* sink.write({
      events: [
        {
          id: EventId.make("event:overlay-run-terminal"),
          type: "run.updated",
          threadId,
          occurredAt: at,
          payload: { ...run, status: "completed", completedAt: at },
        },
      ],
    });
    assert.deepStrictEqual(yield* subscriber.takeAvailable, { kind: "live-overlay-reset" });
    const later = yield* feed.subscribe(threadId);
    assert.isUndefined(yield* later.takeAvailable);
  }).pipe(Effect.scoped, Effect.provide(layer)),
);

it.effect("terminal run invalidates reservations even before an overlay exists", () =>
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const feed = yield* LiveOverlayFeed.LiveOverlayFeed;
    const threadId = yield* addRolledBackRecoveryCandidate("reservation-terminal");
    const run = (yield* store.getThreadProjection(threadId)).runs[0]!;
    const token = yield* feed.publicationLane.withPermit(
      feed.reserveItem(threadId, run.id, TurnItemId.make("item:reservation-terminal")),
    );
    assert.isDefined(token);
    const other = yield* feed.publicationLane.withPermit(
      feed.reserveItem(threadId, RunId.make("run:unrelated"), TurnItemId.make("item:other-run")),
    );
    assert.isDefined(other);
    const at = yield* DateTime.now;
    yield* sink.write({
      events: [
        {
          id: EventId.make("event:reservation-terminal"),
          type: "run.updated",
          threadId,
          occurredAt: at,
          payload: { ...run, status: "completed", completedAt: at },
        },
      ],
    });
    assert.isFalse(yield* feed.publicationLane.withPermit(feed.isItemReservationCurrent(token!)));
    assert.isTrue(yield* feed.publicationLane.withPermit(feed.isItemReservationCurrent(other!)));
  }).pipe(Effect.scoped, Effect.provide(layer)),
);

it.effect(
  "a durable item replacement invalidates a reservation taken before the projection read",
  () =>
    Effect.gen(function* () {
      const sink = yield* EventSink.EventSinkV2;
      const store = yield* ProjectionStore.ProjectionStoreV2;
      const feed = yield* LiveOverlayFeed.LiveOverlayFeed;
      const threadId = yield* addRolledBackRecoveryCandidate("reservation-item");
      const runId = (yield* store.getThreadProjection(threadId)).runs[0]!.id;
      const itemId = TurnItemId.make("item:reservation-item");
      const at = yield* DateTime.now;
      const item = {
        id: itemId,
        threadId,
        runId,
        nodeId: null,
        providerThreadId: null,
        providerTurnId: null,
        nativeItemRef: null,
        parentItemId: null,
        ordinal: 1,
        status: "running" as const,
        title: null,
        startedAt: at,
        completedAt: null,
        updatedAt: at,
        type: "reasoning" as const,
        text: "initial",
        streaming: true,
      };
      yield* sink.write({
        events: [
          {
            id: EventId.make("event:reservation-initial"),
            type: "turn-item.updated",
            threadId,
            occurredAt: at,
            payload: item,
          },
        ],
      });
      const token = yield* feed.publicationLane.withPermit(
        feed.reserveItem(threadId, runId, itemId),
      );
      assert.isDefined(token);
      const old = yield* store.getTurnItem({ threadId, itemId });
      assert.isNotNull(old);
      const rolledBack = yield* sink
        .withProviderBatch(
          sink
            .write({
              events: [
                {
                  id: EventId.make("event:reservation-rollback"),
                  type: "turn-item.updated",
                  threadId,
                  occurredAt: at,
                  payload: { ...item, text: "rolled back" },
                },
              ],
            })
            .pipe(Effect.andThen(Effect.fail("rollback"))),
        )
        .pipe(Effect.exit);
      assert.isTrue(Exit.isFailure(rolledBack));
      assert.isTrue(yield* feed.publicationLane.withPermit(feed.isItemReservationCurrent(token!)));
      yield* sink.write({
        events: [
          {
            id: EventId.make("event:reservation-replacement"),
            type: "turn-item.updated",
            threadId,
            occurredAt: at,
            payload: { ...item, text: "external" },
          },
        ],
      });
      const attempt = yield* feed.publicationLane
        .withPermit(
          feed.publishReserved(
            { threadId, runId, payload: { kind: "turn-item", item: { ...item, text: "stale" } } },
            token!,
          ),
        )
        .pipe(Effect.exit);
      assert.isTrue(Exit.isFailure(attempt));
      yield* Effect.scoped(
        sink.withProviderBatch(
          Effect.gen(function* () {
            yield* sink.write({
              events: [
                {
                  id: EventId.make("event:reservation-batch"),
                  type: "turn-item.updated",
                  threadId,
                  occurredAt: at,
                  payload: { ...item, text: "committing" },
                },
              ],
            });
            const duringBatch = yield* feed.publicationLane.withPermit(
              feed.reserveItem(threadId, runId, itemId),
            );
            assert.isDefined(duringBatch);
            yield* Effect.addFinalizer(() =>
              feed.publicationLane.withPermit(
                feed.isItemReservationCurrent(duringBatch!).pipe(
                  Effect.tap((valid) => Effect.sync(() => assert.isFalse(valid))),
                  Effect.asVoid,
                ),
              ),
            );
          }),
        ),
      );
      const subscriber = yield* feed.subscribe(threadId);
      assert.isUndefined(yield* subscriber.takeAvailable);
    }).pipe(Effect.scoped, Effect.provide(layer)),
);

it.effect("thread deletion invalidates reservations for every run before overlay publication", () =>
  Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    const store = yield* ProjectionStore.ProjectionStoreV2;
    const feed = yield* LiveOverlayFeed.LiveOverlayFeed;
    const threadId = yield* addRolledBackRecoveryCandidate("reservation-thread-delete");
    const projection = yield* store.getThreadProjection(threadId);
    const runId = projection.runs[0]!.id;
    const token = yield* feed.publicationLane.withPermit(
      feed.reserveItem(threadId, runId, TurnItemId.make("item:reservation-thread-delete")),
    );
    assert.isDefined(token);
    const at = yield* DateTime.now;
    yield* sink.write({
      events: [
        {
          id: EventId.make("event:reservation-thread-delete"),
          type: "thread.deleted",
          threadId,
          occurredAt: at,
          payload: projection.thread,
        },
      ],
    });
    assert.isFalse(yield* feed.publicationLane.withPermit(feed.isItemReservationCurrent(token!)));
  }).pipe(Effect.scoped, Effect.provide(layer)),
);
