import { assert, it } from "@effect/vitest";
import {
  NodeId,
  RunId,
  ThreadId,
  TurnItemId,
  type OrchestrationV2ExecutionNode,
} from "@goat/contracts";
import * as Effect from "effect/Effect";
import * as SecureRandom from "effect/crypto/SecureRandom";
import { makeLiveOverlayFeed } from "./LiveOverlayFeed.ts";

it.effect("isolates subscribers and coalesces overlays without a journal cursor", () =>
  Effect.gen(function* () {
    const feed = yield* makeLiveOverlayFeed();
    const threadId = ThreadId.make("thread:overlay");
    const runId = RunId.make("run:overlay");
    const nodeId = NodeId.make("node:overlay");
    const node: OrchestrationV2ExecutionNode = {
      id: nodeId,
      threadId,
      runId,
      parentNodeId: null,
      rootNodeId: nodeId,
      kind: "root_turn",
      status: "running",
      countsForRun: true,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      runtimeRequestId: null,
      checkpointScopeId: null,
      startedAt: null,
      completedAt: null,
    };
    const before = yield* feed.publish({ threadId, runId, payload: { kind: "node", node } });
    const first = yield* feed.subscribe(threadId);
    assert.deepStrictEqual(yield* first.take, before);
    const second = yield* feed.subscribe(ThreadId.make("thread:other"));
    const old = yield* feed.publish({ threadId, runId, payload: { kind: "node", node } });
    const latest = yield* feed.publish({ threadId, runId, payload: { kind: "node", node } });
    yield* feed.checkpointCommitted(
      { threadId, runId, payload: { kind: "node", node } },
      old.revision,
      7,
    );
    assert.deepStrictEqual(yield* first.reconcile(7), undefined);
    assert.strictEqual(latest.revision, old.revision + 1);
    assert.deepStrictEqual(yield* first.take, latest);
    yield* feed.publish({
      threadId: ThreadId.make("thread:other"),
      runId,
      payload: { kind: "node", node },
    });
    const other = yield* second.take;
    assert.strictEqual(other.kind, "live-overlay");
    assert.isFalse("sequence" in other);
    yield* feed.release({ threadId, runId, payload: { kind: "node", node } }, latest.revision);
    const afterRelease = yield* feed.subscribe(threadId);
    assert.isUndefined(yield* afterRelease.takeAvailable);
    yield* feed.resetSubscribers(threadId);
    assert.deepStrictEqual(yield* afterRelease.take, { kind: "live-overlay-reset" });
  }).pipe(Effect.scoped, Effect.provide(SecureRandom.layerWebCrypto)),
);

it.effect("resets a slow subscriber after more than 64 distinct entities", () =>
  Effect.gen(function* () {
    const feed = yield* makeLiveOverlayFeed();
    const threadId = ThreadId.make("thread:overlay-overflow");
    const runId = RunId.make("run:overlay-overflow");
    const subscriber = yield* feed.subscribe(threadId);
    for (let i = 0; i < 65; i++) {
      const id = NodeId.make(`node:overlay-overflow:${i}`);
      yield* feed.publish({
        threadId,
        runId,
        payload: {
          kind: "node",
          node: {
            id,
            threadId,
            runId,
            parentNodeId: null,
            rootNodeId: id,
            kind: "root_turn",
            status: "running",
            countsForRun: true,
            providerThreadId: null,
            providerTurnId: null,
            nativeItemRef: null,
            runtimeRequestId: null,
            checkpointScopeId: null,
            startedAt: null,
            completedAt: null,
          },
        },
      });
    }
    assert.deepStrictEqual(yield* subscriber.take, { kind: "live-overlay-reset" });
  }).pipe(Effect.scoped, Effect.provide(SecureRandom.layerWebCrypto)),
);

it.effect(
  "durable replacement invalidates a reservation before it can publish another overlay",
  () =>
    Effect.gen(function* () {
      const feed = yield* makeLiveOverlayFeed();
      const threadId = ThreadId.make("thread:overlay-reservation");
      const itemId = TurnItemId.make("item:overlay-reservation");
      const runId = RunId.make("run:overlay-reservation");
      const token = yield* feed.publicationLane.withPermit(
        feed.reserveItem(threadId, runId, itemId),
      );
      assert.isDefined(token);
      yield* feed.publicationLane.withPermit(feed.invalidateItem(threadId, itemId));
      assert.isFalse(yield* feed.publicationLane.withPermit(feed.isItemReservationCurrent(token!)));
      const fresh = yield* feed.publicationLane.withPermit(
        feed.reserveItem(threadId, runId, itemId),
      );
      assert.isTrue(yield* feed.publicationLane.withPermit(feed.isItemReservationCurrent(fresh!)));
      yield* feed.publicationLane.withPermit(feed.releaseItemReservation(fresh!));
      assert.isFalse(yield* feed.publicationLane.withPermit(feed.isItemReservationCurrent(fresh!)));
    }).pipe(Effect.scoped, Effect.provide(SecureRandom.layerWebCrypto)),
);

it.effect("limits reservations and reuses capacity after release or invalidation", () =>
  Effect.gen(function* () {
    const feed = yield* makeLiveOverlayFeed();
    const threadId = ThreadId.make("thread:reservation-capacity");
    const runId = RunId.make("run:reservation-capacity");
    const itemId = TurnItemId.make("item:reservation-capacity");
    const tokens = yield* Effect.forEach(Array.from({ length: 1024 }), () =>
      feed.publicationLane.withPermit(feed.reserveItem(threadId, runId, itemId)),
    );
    assert.isTrue(tokens.every((token) => token !== undefined));
    assert.isUndefined(
      yield* feed.publicationLane.withPermit(feed.reserveItem(threadId, runId, itemId)),
    );
    yield* feed.publicationLane.withPermit(feed.releaseItemReservation(tokens[0]!));
    assert.isDefined(
      yield* feed.publicationLane.withPermit(feed.reserveItem(threadId, runId, itemId)),
    );
    yield* feed.publicationLane.withPermit(feed.invalidateItem(threadId, itemId));
    assert.isDefined(
      yield* feed.publicationLane.withPermit(feed.reserveItem(threadId, runId, itemId)),
    );
    const huge = TurnItemId.make("x".repeat(16 * 1024 * 1024));
    assert.isUndefined(
      yield* feed.publicationLane.withPermit(feed.reserveItem(threadId, runId, huge)),
    );
  }).pipe(Effect.scoped, Effect.provide(SecureRandom.layerWebCrypto)),
);
