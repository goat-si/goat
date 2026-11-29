import { assert, it } from "@effect/vitest";
import {
  EventId,
  MessageId,
  ProviderDriverKind,
  ProviderTurnId,
  ThreadId,
  type OrchestrationV2DomainEvent,
} from "@goat/contracts";
import * as KeyedLock from "@goat/shared/KeyedLock";
import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as Cause from "effect/Cause";
import * as ConfigProvider from "effect/ConfigProvider";
import * as Tracer from "effect/Tracer";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as EventSink from "./EventSink.ts";
import * as EventStore from "./EventStore.ts";
import * as ProjectionStore from "./ProjectionStore.ts";
import { layerTest, makeThread, threadCreatedEvent } from "./FoundationPersistence.testkit.ts";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
import * as ProviderCommitBatch from "./ProviderCommitBatch.ts";
import { ThreadArchiveGate, type ThreadArchiveGateSlot } from "./ThreadArchiveGate.ts";
import * as SqlClient from "effect/sql/SqlClient";
import * as Option from "effect/Option";

const driver = ProviderDriverKind.make("codex");
function event(index: number, text = `delta:${index}`): ProviderAdapter.ProviderAdapterV2Event {
  const threadId = ThreadId.make("single-thread");
  const now = DateTime.makeUnsafe("2026-11-03T00:00:00Z");
  return {
    type: "message.updated",
    driver,
    message: {
      id: MessageId.make("single-message"),
      threadId,
      runId: null,
      nodeId: null,
      createdBy: "agent",
      creationSource: "provider",
      role: "assistant",
      text,
      attachments: [],
      streaming: true,
      createdAt: now,
      updatedAt: now,
    },
  };
}
const control: ProviderAdapter.ProviderAdapterV2Event = {
  type: "background_work.updated",
  driver,
  providerTurnId: ProviderTurnId.make("turn"),
  pending: false,
};

it.effect("does not enter the archive gate during a provider batch transaction", () => {
  const transactionStates: boolean[] = [];
  let inTransaction: Effect.Effect<boolean> = Effect.succeed(false);
  let pending = false;
  const gate: ThreadArchiveGateSlot = {
    install: () => undefined,
    changed: () => undefined,
    read: (_threadId, effect) =>
      Effect.suspend(() =>
        pending
          ? inTransaction.pipe(
              Effect.tap((active) =>
                Effect.sync(() => {
                  transactionStates.push(active);
                  pending = false;
                }),
              ),
              Effect.andThen(effect),
            )
          : effect,
      ),
  };
  return Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient;
    inTransaction = Effect.serviceOption(sql.transactionService).pipe(Effect.map(Option.isSome));
    const sink = yield* EventSink.EventSinkV2;
    const projections = yield* ProjectionStore.ProjectionStoreV2;
    const now = yield* DateTime.now;
    const thread = makeThread(ThreadId.make("thread:batch-archive-order"), now);
    yield* sink.write({
      events: [threadCreatedEvent({ id: "archive-order-create", thread, now })],
    });
    transactionStates.length = 0;
    pending = true;
    yield* projections.getThreadRecords(thread.id, ["turnItems"]);
    pending = true;
    yield* sink.withProviderBatch(projections.getThreadRecords(thread.id, ["turnItems"]));
    assert.deepEqual(transactionStates, [false]);
  }).pipe(
    Effect.provide(Layer.fresh(layerTest)),
    Effect.provideService(ThreadArchiveGate, gate),
    Effect.scoped,
  );
});

const recordBatches = Effect.fn("test.recordProviderBatches")(function* (
  beforeCommit: Effect.Effect<void> = Effect.void,
) {
  const output = yield* Queue.unbounded<ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event>>();
  let current: ProviderAdapter.ProviderAdapterV2Event[] = [];
  const coordinator = yield* ProviderCommitBatch.make(
    (work) =>
      Effect.gen(function* () {
        yield* beforeCommit;
        current = [];
        yield* work;
        if (current.length > 0) yield* Queue.offer(output, current);
      }),
    true,
  );
  const process = (raw: ProviderAdapter.ProviderAdapterV2Event) =>
    raw.type === "background_work.updated"
      ? Queue.offer(output, [raw]).pipe(Effect.asVoid)
      : Effect.sync(() => {
          current.push(raw);
        });
  return { ...coordinator, process, output };
});

it.effect("publishes preceding snapshots before a control", () =>
  Effect.gen(function* () {
    const recorder = yield* recordBatches();
    const input = yield* Queue.unbounded<ProviderAdapter.ProviderAdapterV2Event>();
    const consumer = yield* recorder
      .consume(Stream.fromQueue(input), recorder.process, Effect.succeed(true))
      .pipe(Effect.forkScoped);
    yield* Queue.offer(input, event(1));
    assert.deepEqual(yield* Queue.take(recorder.output), [event(1)]);
    yield* Queue.offer(input, event(2));
    yield* Queue.offer(input, control);
    assert.deepEqual(yield* Queue.take(recorder.output), [event(2)]);
    assert.deepEqual(yield* Queue.take(recorder.output), [control]);
    yield* Fiber.join(consumer);
  }).pipe(Effect.scoped),
);

it.effect("publishes isolated snapshots without advancing the clock", () =>
  Effect.gen(function* () {
    const recorder = yield* recordBatches();
    const input = yield* Queue.unbounded<ProviderAdapter.ProviderAdapterV2Event>();
    const pulled = yield* Queue.unbounded<ProviderAdapter.ProviderAdapterV2Event>();
    yield* recorder
      .consume(
        Stream.fromQueue(input).pipe(Stream.tap((raw) => Queue.offer(pulled, raw))),
        recorder.process,
        Effect.succeed(false),
      )
      .pipe(Effect.forkScoped);
    for (const raw of [event(1), event(2)]) {
      yield* Queue.offer(input, raw);
      yield* Queue.take(pulled);
      yield* TestClock.adjust(0);
      const published = yield* Queue.poll(recorder.output);
      assert.equal(published._tag, "Some");
      if (published._tag === "Some") assert.deepEqual(published.value, [raw]);
    }
  }).pipe(Effect.scoped),
);

it.effect("bounds transactions by count and bytes, including the final partial group", () =>
  Effect.gen(function* () {
    const workloads = [
      { events: Array.from({ length: 129 }, (_, index) => event(index)) },
      { events: [event(0), event(1, "x".repeat(1024 * 1024)), event(2)] },
      {
        events: [event(0, "x".repeat(600_000)), event(1, "y".repeat(600_000)), event(2)],
      },
    ];
    for (const { events } of workloads) {
      const recorder = yield* recordBatches();
      const pulled = yield* Deferred.make<void>();
      let arrivals = 0;
      const consumer = yield* recorder
        .consume(
          Stream.fromArray(events).pipe(
            Stream.tap(() =>
              ++arrivals === events.length ? Deferred.succeed(pulled, undefined) : Effect.void,
            ),
          ),
          recorder.process,
          Effect.succeed(false),
        )
        .pipe(Effect.forkScoped({ startImmediately: true }));
      yield* Deferred.await(pulled);
      yield* TestClock.adjust(0);
      yield* recorder.barrier(Effect.void);
      yield* Fiber.join(consumer);
      const batches = yield* Queue.takeAll(recorder.output);
      assert.isTrue(batches.every((batch) => batch.length <= 64));
      if (events.length === 129) assert.isTrue(batches.some((batch) => batch.length > 1));
      assert.isTrue(
        batches.every(
          (batch) =>
            batch.length === 1 ||
            batch.reduce((bytes, raw) => bytes + Buffer.byteLength(JSON.stringify(raw)), 0) <=
              1024 * 1024,
        ),
      );
      assert.deepEqual(batches.flat(), events);
    }
  }).pipe(Effect.scoped),
);

it.effect("keeps updates immediate and ordered when batching is disabled", () =>
  Effect.gen(function* () {
    const seen: ProviderAdapter.ProviderAdapterV2Event[] = [];
    const coordinator = yield* ProviderCommitBatch.make(() => Effect.die("must not batch"), false);
    yield* coordinator.consume(
      Stream.make(event(1), control, event(2)),
      (raw) =>
        Effect.sync(() => {
          seen.push(raw);
        }),
      Effect.succeed(false),
    );
    assert.deepEqual(seen, [event(1), control, event(2)]);
  }).pipe(Effect.scoped),
);

it.effect.each([
  { streams: 1, updates: 10 },
  { streams: 10, updates: 1 },
  { streams: 10, updates: 10 },
])(
  "shares bounded transactions across $streams streams with $updates updates each",
  ({ streams, updates }) =>
    Effect.gen(function* () {
      const coordinator = yield* recordBatches();
      const inputs = yield* Effect.forEach(Array.from({ length: streams }), () =>
        Queue.unbounded<ProviderAdapter.ProviderAdapterV2Event>(),
      );
      const pulled = yield* Deferred.make<void>();
      let arrivals = 0;
      const consumers = yield* Effect.forEach(inputs, (input) =>
        coordinator
          .consume(
            Stream.fromQueue(input).pipe(
              Stream.tap(() => {
                arrivals++;
                return arrivals === streams * updates
                  ? Deferred.succeed(pulled, undefined)
                  : Effect.void;
              }),
            ),
            coordinator.process,
            Effect.succeed(true),
          )
          .pipe(Effect.forkScoped({ startImmediately: true })),
      );
      for (let n = 0; n < updates; n++) {
        for (let stream = 0; stream < streams; stream++)
          yield* Queue.offer(inputs[stream]!, event(stream * updates + n));
      }
      yield* Deferred.await(pulled);
      yield* TestClock.adjust(0);

      yield* coordinator.barrier(Effect.void);
      const batches: Array<ReadonlyArray<ProviderAdapter.ProviderAdapterV2Event>> = [];
      let count = 0;
      while (count < streams * updates) {
        const batch = yield* Queue.take(coordinator.output);
        batches.push(batch);
        count += batch.length;
      }
      assert.deepEqual(
        batches.map((batch) => batch.length),
        streams * updates > 64 ? [64, 36] : [10],
      );
      assert.equal(
        new Set(
          batches
            .flat()
            .flatMap((raw) => (raw.type === "message.updated" ? [raw.message.text] : [])),
        ).size,
        streams * updates,
      );
      for (const input of inputs) yield* Queue.offer(input, control);
      yield* Effect.forEach(consumers, Fiber.join);
    }).pipe(Effect.scoped),
);

it.effect("does not hold the shared worker while one consumer checks background work", () =>
  Effect.gen(function* () {
    const checking = yield* Deferred.make<void>();
    const release = yield* Deferred.make<void>();
    const coordinator = yield* ProviderCommitBatch.make((work) => work, true);
    const consumer = yield* coordinator
      .consume(
        Stream.make(control),
        () => Effect.void,
        Deferred.succeed(checking, undefined).pipe(
          Effect.andThen(Deferred.await(release)),
          Effect.as(true),
        ),
      )
      .pipe(Effect.forkScoped({ startImmediately: true }));
    yield* Deferred.await(checking);
    assert.equal(
      yield* coordinator.barrier(Effect.succeed("another run can commit")),
      "another run can commit",
    );
    yield* Deferred.succeed(release, undefined);
    yield* Fiber.join(consumer);
  }).pipe(Effect.scoped),
);

it.effect.each(["job", "commit"] as const)(
  "isolates a %s failure at its transaction boundary",
  (mode) =>
    Effect.gen(function* () {
      const coordinator = yield* ProviderCommitBatch.make(
        (work) =>
          mode === "commit"
            ? work.pipe(
                Effect.andThen(
                  Effect.fail(new ProviderCommitBatch.CommitBatchError({ cause: "COMMIT failed" })),
                ),
              )
            : work,
        true,
      );
      const inputs = yield* Effect.forEach([0, 1], () =>
        Queue.unbounded<ProviderAdapter.ProviderAdapterV2Event>(),
      );
      const consumers = yield* Effect.forEach(inputs, (input, index) =>
        coordinator
          .consume(
            Stream.fromQueue(input),
            () => (mode === "job" && index === 1 ? Effect.fail("invalid update") : Effect.void),
            Effect.succeed(true),
          )
          .pipe(Effect.exit, Effect.forkScoped({ startImmediately: true })),
      );
      for (const input of inputs) yield* Queue.offer(input, event(0));
      yield* TestClock.adjust(0);
      yield* coordinator.barrier(Effect.void);
      assert.isTrue(Exit.isFailure(yield* Fiber.join(consumers[1]!)));
      if (mode === "commit") assert.isTrue(Exit.isFailure(yield* Fiber.join(consumers[0]!)));
      else {
        assert.isUndefined(consumers[0]!.pollUnsafe());
        yield* Queue.offer(inputs[0]!, control);
        assert.isTrue(Exit.isSuccess(yield* Fiber.join(consumers[0]!)));
      }
      assert.equal(yield* coordinator.barrier(Effect.succeed("recovered")), "recovered");
      assert.deepEqual(
        yield* coordinator.barrier(Effect.fail("original error")).pipe(Effect.exit),
        Exit.fail("original error"),
      );
    }).pipe(Effect.scoped),
);

it.effect("keeps a transaction failure when rolling back one failed snapshot", () =>
  Effect.gen(function* () {
    const transactionError = new ProviderCommitBatch.CommitBatchError({ cause: "ROLLBACK failed" });
    const coordinator = yield* ProviderCommitBatch.make(
      (work) => work.pipe(Effect.mapError(() => transactionError)),
      true,
    );
    const exit = yield* coordinator
      .consume(
        Stream.concat(Stream.make(event(1)), Stream.never),
        () => Effect.fail("invalid snapshot"),
        Effect.succeed(false),
      )
      .pipe(Effect.exit);
    assert.isTrue(Exit.isFailure(exit));
    if (Exit.isFailure(exit)) assert.strictEqual(Cause.squash(exit.cause), transactionError);
  }).pipe(Effect.scoped),
);

it.effect(
  "allows a command holding the thread lock to commit while a provider control waits for it",
  () =>
    Effect.gen(function* () {
      const coordinator = yield* ProviderCommitBatch.make((work) => work, true);
      const locks = yield* KeyedLock.make<ThreadId>();
      const threadId = ThreadId.make("locked-thread");
      const held = yield* Deferred.make<void>();
      const waiting = yield* Deferred.make<void>();
      const committed = yield* Deferred.make<void>();
      const command = yield* locks
        .withLock(
          threadId,
          Deferred.succeed(held, undefined).pipe(
            Effect.andThen(Deferred.await(waiting)),
            Effect.andThen(coordinator.barrier(Deferred.succeed(committed, undefined))),
          ),
        )
        .pipe(Effect.forkScoped({ startImmediately: true }));
      yield* Deferred.await(held);
      const consumer = yield* coordinator
        .consume(
          Stream.make(control),
          () =>
            Deferred.succeed(waiting, undefined).pipe(
              Effect.andThen(locks.withLock(threadId, Effect.void)),
            ),
          Effect.succeed(true),
        )
        .pipe(Effect.forkScoped({ startImmediately: true }));
      yield* Deferred.await(waiting);
      yield* TestClock.adjust(0);
      assert.isTrue(yield* Deferred.isDone(committed));
      yield* Fiber.join(command);
      yield* Fiber.join(consumer);
    }).pipe(Effect.scoped),
);

it.effect.each([false, true])(
  "batches work accumulated behind a busy writer with cancellation=%s",
  (cancel) =>
    Effect.gen(function* () {
      const started = yield* Deferred.make<void>();
      const release = yield* Deferred.make<void>();
      let first = true;
      const recorder = yield* recordBatches(
        Effect.gen(function* () {
          if (!first) return;
          first = false;
          yield* Deferred.succeed(started, undefined);
          yield* Deferred.await(release);
        }),
      );
      const leading = yield* recorder
        .consume(Stream.make(event(-1)), recorder.process, Effect.succeed(false))
        .pipe(Effect.forkScoped({ startImmediately: true }));
      yield* Deferred.await(started);
      const pulled = yield* Deferred.make<void>();
      let arrivals = 0;
      const consumers = yield* Effect.forEach(Array.from({ length: 10 }), (_, index) =>
        recorder
          .consume(
            Stream.make(event(index)).pipe(
              Stream.tap(() =>
                ++arrivals === 10 ? Deferred.succeed(pulled, undefined) : Effect.void,
              ),
            ),
            recorder.process,
            Effect.succeed(false),
          )
          .pipe(Effect.forkScoped({ startImmediately: true })),
      );
      yield* Deferred.await(pulled);
      yield* TestClock.adjust(0);
      if (cancel) yield* Fiber.interrupt(consumers[0]!);
      assert.equal(yield* Queue.size(recorder.output), 0);
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(leading);
      yield* Effect.forEach(consumers.slice(cancel ? 1 : 0), Fiber.join);
      assert.deepEqual(yield* Queue.takeAll(recorder.output), [
        [event(-1)],
        Array.from({ length: cancel ? 9 : 10 }, (_, index) => event(index + (cancel ? 1 : 0))),
      ]);
    }).pipe(Effect.scoped),
);

it.effect.each(["failure", "stop"] as const)(
  "flushes the prefix and respects a source %s barrier",
  (mode) =>
    Effect.gen(function* () {
      const seen: ProviderAdapter.ProviderAdapterV2Event[] = [];
      const coordinator = yield* ProviderCommitBatch.make((work) => work, true);
      const source =
        mode === "failure"
          ? Stream.concat(Stream.make(event(1), event(2)), Stream.fail("provider failed"))
          : Stream.make(event(1), control, event(2));
      const exit = yield* coordinator
        .consume(
          source,
          (raw) =>
            Effect.sync(() => {
              seen.push(raw);
            }),
          Effect.succeed(mode === "stop"),
        )
        .pipe(Effect.exit);
      assert.deepEqual(seen, mode === "failure" ? [event(1), event(2)] : [event(1), control]);
      assert.equal(Exit.isFailure(exit), mode === "failure");
      assert.equal(
        yield* coordinator.barrier(Effect.succeed("still available")),
        "still available",
      );
    }).pipe(Effect.scoped),
);

it.effect("does not force a separate commit for every consumer that ends", () =>
  Effect.gen(function* () {
    const pulled = yield* Deferred.make<void>();
    let arrivals = 0;
    const coordinator = yield* recordBatches();
    for (let index = 0; index < 10; index++) {
      yield* coordinator
        .consume(
          Stream.make(event(index)).pipe(
            Stream.tap(() =>
              ++arrivals === 10 ? Deferred.succeed(pulled, undefined) : Effect.void,
            ),
          ),
          coordinator.process,
          Effect.succeed(false),
        )
        .pipe(Effect.forkScoped({ startImmediately: true }));
    }
    yield* Deferred.await(pulled);
    yield* TestClock.adjust(0);
    yield* coordinator.barrier(Effect.void);
    assert.deepEqual(
      (yield* Queue.takeAll(coordinator.output)).map((batch) => batch.length),
      [10],
    );
  }).pipe(Effect.scoped),
);

it.effect("settles calls made after the coordinator's scope closes", () =>
  Effect.gen(function* () {
    const coordinator = yield* ProviderCommitBatch.make((work) => work, true).pipe(Effect.scoped);
    const exit = yield* coordinator
      .barrier(Effect.die("must not execute after shutdown"))
      .pipe(Effect.exit);
    assert.isTrue(Exit.isFailure(exit) && Cause.hasInterruptsOnly(exit.cause));
  }),
);

it.effect(
  "commits an ordered provider batch atomically and publishes only after the outer commit",
  () =>
    Effect.gen(function* () {
      const sink = yield* EventSink.EventSinkV2;
      const projections = yield* ProjectionStore.ProjectionStoreV2;
      const store = yield* EventStore.EventStoreV2;
      const now = yield* DateTime.now;
      const thread = makeThread(ThreadId.make("thread:single-stream-batch"), now);
      yield* sink.write({ events: [threadCreatedEvent({ id: "batch-created", thread, now })] });
      const message = (id: string): OrchestrationV2DomainEvent => ({
        id: EventId.make(id),
        type: "message.updated",
        threadId: thread.id,
        occurredAt: now,
        payload: {
          id: MessageId.make("batch-message"),
          threadId: thread.id,
          runId: null,
          nodeId: null,
          createdBy: "agent",
          creationSource: "provider",
          role: "assistant",
          text: id,
          streaming: true,
          attachments: [],
          createdAt: now,
          updatedAt: now,
        },
      });
      const highWater = yield* sink.latestSequence();
      const callerError = { _tag: "CallerError" } as const;
      assert.strictEqual(
        yield* sink.withProviderBatch(Effect.fail(callerError)).pipe(Effect.flip),
        callerError,
      );
      const failed = yield* sink
        .withProviderBatch(
          Effect.gen(function* () {
            yield* sink.write({ events: [message("batch-duplicate")] });
            yield* sink.write({ events: [message("batch-duplicate")] });
          }),
        )
        .pipe(Effect.exit);
      assert.isTrue(Exit.isFailure(failed));
      assert.equal(yield* sink.latestSequence(), highWater);
      assert.isEmpty((yield* projections.getThreadRecords(thread.id, ["messages"])).messages);

      const firstPublished = yield* Deferred.make<void>();
      const writesApplied = yield* Deferred.make<void>();
      const release = yield* Deferred.make<void>();
      const live = yield* sink.stream({ afterSequence: highWater }).pipe(
        Stream.tap(() => Deferred.succeed(firstPublished, undefined)),
        Stream.take(2),
        Stream.runCollect,
        Effect.forkScoped({ startImmediately: true }),
      );
      const batch = yield* sink
        .withProviderBatch(
          Effect.gen(function* () {
            yield* sink.write({ events: [message("batch-first")] });
            yield* sink.write({ events: [message("batch-second")] });
            assert.equal(
              (yield* projections.getThreadRecords(thread.id, ["messages"])).messages[0]?.text,
              "batch-second",
            );
            yield* Deferred.succeed(writesApplied, undefined);
            yield* Deferred.await(release);
          }),
        )
        .pipe(Effect.forkScoped({ startImmediately: true }));
      yield* Deferred.await(writesApplied);
      yield* TestClock.adjust(0);
      assert.isFalse(yield* Deferred.isDone(firstPublished));
      assert.isUndefined(yield* Effect.sync(() => batch.pollUnsafe()));
      yield* Deferred.succeed(release, undefined);
      yield* Fiber.join(batch);
      const published = yield* Fiber.join(live);
      assert.deepEqual(
        published.map((stored) => stored.event.id),
        ["batch-first", "batch-second"],
      );
      assert.deepEqual(
        yield* store.read({ afterSequence: highWater }).pipe(Stream.runCollect),
        published,
      );
    }).pipe(Effect.provide(Layer.fresh(layerTest)), Effect.scoped),
);

it.effect.each(
  (["none", "duplicate", "after-write"] as const).flatMap((failure) =>
    [1, 10].map((streams) => ({ failure, streams })),
  ),
)(
  "shares the writer and isolates failure=$failure across $streams independent consumers",
  ({ failure, streams }) => {
    const rollback = failure !== "none";
    const failedIndex = streams - 1;
    const jobError = { _tag: "InvalidUpdate" } as const;
    const writes: number[] = [];
    const tracer = Tracer.make({
      span(options) {
        const span = new Tracer.NativeSpan(options);
        const end = span.end.bind(span);
        span.end = (time, exit) => {
          end(time, exit);
          if (span.name === "orchestrationV2.EventSink.providerBatch" && Exit.isSuccess(exit)) {
            writes.push(Number(span.attributes.get("orchestration_v2.batch_writes")));
          }
        };
        return span;
      },
    });
    return Effect.gen(function* () {
      const sink = yield* EventSink.EventSinkV2;
      const projections = yield* ProjectionStore.ProjectionStoreV2;
      const now = yield* DateTime.now;
      const threads = Array.from({ length: streams }, (_, index) =>
        makeThread(ThreadId.make(`shared:${index}`), now),
      );
      yield* sink.write({
        events: threads.map((thread, index) =>
          threadCreatedEvent({ id: `created:${index}`, thread, now }),
        ),
      });
      const highWater = yield* sink.latestSequence();
      const store = yield* EventStore.EventStoreV2;
      const publications = yield* Queue.unbounded<EventId>();
      yield* sink.stream({ afterSequence: highWater }).pipe(
        Stream.runForEach((stored) => Queue.offer(publications, stored.event.id)),
        Effect.forkScoped({ startImmediately: true }),
      );
      const pulled = yield* Deferred.make<void>();
      let arrivals = 0;
      const inputs = yield* Effect.forEach(threads, () =>
        Queue.unbounded<ProviderAdapter.ProviderAdapterV2Event>(),
      );
      const consumers = yield* Effect.forEach(inputs, (input, index) =>
        sink
          .consumeProviderEvents(
            Stream.fromQueue(input).pipe(
              Stream.tap(() =>
                ++arrivals === streams ? Deferred.succeed(pulled, undefined) : Effect.void,
              ),
            ),
            (raw) =>
              raw.type === "message.updated"
                ? sink
                    .write({
                      events: [
                        {
                          id: EventId.make(
                            failure === "duplicate" && index === failedIndex
                              ? "created:0"
                              : `shared-event:${index}`,
                          ),
                          threadId: raw.message.threadId,
                          occurredAt: now,
                          type: "message.updated",
                          payload: raw.message,
                        },
                      ],
                    })
                    .pipe(
                      Effect.andThen(
                        failure === "after-write" && index === failedIndex
                          ? Effect.fail(jobError)
                          : Effect.void,
                      ),
                    )
                : Effect.void,
            Effect.succeed(false),
            Effect.succeed(true),
          )
          .pipe(Effect.exit, Effect.forkScoped({ startImmediately: true })),
      );
      for (let index = 0; index < threads.length; index++) {
        yield* Queue.offer(inputs[index]!, {
          type: "message.updated",
          driver: ProviderDriverKind.make("codex"),
          message: {
            id: MessageId.make(`message:${index}`),
            threadId: threads[index]!.id,
            runId: null,
            nodeId: null,
            createdBy: "agent",
            creationSource: "provider",
            role: "assistant",
            text: `stream:${index}`,
            streaming: true,
            attachments: [],
            createdAt: now,
            updatedAt: now,
          },
        });
      }
      yield* Deferred.await(pulled);
      yield* TestClock.adjust(0);
      yield* sink.write({ events: [] });
      if (rollback) {
        const exit = yield* Fiber.join(consumers[failedIndex]!);
        assert.isTrue(Exit.isFailure(exit));
        if (failure === "after-write" && Exit.isFailure(exit))
          assert.strictEqual(Cause.squash(exit.cause), jobError);
      }
      yield* TestClock.adjust(0);
      const replay = yield* store.read({ afterSequence: highWater }).pipe(Stream.runCollect);
      assert.deepEqual(
        replay.length === 0 ? [] : yield* Queue.takeN(publications, replay.length),
        replay.map((stored) => stored.event.id),
      );
      assert.equal(yield* Queue.size(publications), 0);
      assert.deepEqual(writes, rollback && streams === 1 ? [] : [streams - (rollback ? 1 : 0)]);
      assert.equal(yield* sink.latestSequence(), highWater + streams - (rollback ? 1 : 0));
      for (let index = 0; index < threads.length; index++) {
        assert.lengthOf(
          (yield* projections.getThreadRecords(threads[index]!.id, ["messages"])).messages,
          rollback && index === failedIndex ? 0 : 1,
        );
      }
    }).pipe(
      Effect.scoped,
      Effect.provide(Layer.fresh(layerTest)),
      Effect.withTracer(tracer),
      Effect.withTracerEnabled(true),
      Effect.provideService(
        ConfigProvider.ConfigProvider,
        ConfigProvider.fromUnknown({ GOAT_PROVIDER_COMMIT_BATCHING: true }),
      ),
    );
  },
);
