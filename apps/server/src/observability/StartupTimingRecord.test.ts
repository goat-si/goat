import { it } from "@effect/vitest";
import { assert } from "vite-plus/test";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as TestClock from "effect/testing/TestClock";
import * as StartupTimingRecord from "./StartupTimingRecord.ts";

it.effect("finalizes once a minute after ready with bounded phases and first requests", () =>
  Effect.gen(function* () {
    const lines = yield* Queue.unbounded<string>();
    yield* Effect.gen(function* () {
      const timing = yield* StartupTimingRecord.StartupTimingRecord;
      yield* timing.listen;
      for (let i = 0; i < 45; i++) yield* timing.phase(`phase-${i}`, i);
      yield* TestClock.adjust("1 second");
      yield* timing.commandReady;
      yield* timing.ready;
      yield* timing.activationStart;
      yield* timing.firstRpc;
      yield* timing.firstMcp;
      yield* timing.stall(3000);
      yield* timing.stall(5000);
      yield* TestClock.adjust("60 seconds");
      const record = JSON.parse(yield* Queue.take(lines));
      assert.equal(record.finalizedBy, "first-minute");
      assert.equal(record.phases.length, 40);
      assert.equal(record.listenMs, 0);
      assert.equal(record.commandReadyMs, 1000);
      assert.equal(record.readyMs, 1000);
      assert.equal(record.activationStartMs, 1000);
      assert.equal(record.firstRpcMs, 1000);
      assert.equal(record.firstMcpMs, 1000);
      assert.equal(record.stalls60s, 2);
      assert.equal(record.maxStall60sMs, 5000);
    }).pipe(
      Effect.provide(
        StartupTimingRecord.layerWith((line) => Queue.offer(lines, line).pipe(Effect.asVoid), 0),
      ),
      Effect.scoped,
    );
    assert.equal(yield* Queue.size(lines), 0);
  }).pipe(Effect.scoped),
);

it.effect("shutdown writes once even before readiness", () =>
  Effect.gen(function* () {
    const lines = yield* Queue.unbounded<string>();
    yield* Effect.gen(function* () {
      const timing = yield* StartupTimingRecord.StartupTimingRecord;
      yield* timing.listen;
    }).pipe(
      Effect.provide(
        StartupTimingRecord.layerWith((line) => Queue.offer(lines, line).pipe(Effect.asVoid), 0),
      ),
      Effect.scoped,
    );
    const record = JSON.parse(yield* Queue.take(lines));
    assert.equal(record.finalizedBy, "shutdown");
    assert.isNull(record.readyMs);
    assert.isNull(record.firstRpcMs);
    assert.isNull(record.firstMcpMs);
    assert.equal(yield* Queue.size(lines), 0);
  }).pipe(Effect.scoped),
);

it.effect("records phase duration and activation start through the startup wrapper", () =>
  Effect.gen(function* () {
    const lines = yield* Queue.unbounded<string>();
    yield* Effect.gen(function* () {
      yield* StartupTimingRecord.runStartupPhase("activation", Effect.sleep("2 seconds")).pipe(
        Effect.forkScoped,
      );
      yield* TestClock.adjust("2 seconds");
    }).pipe(
      Effect.provide(
        StartupTimingRecord.layerWith((line) => Queue.offer(lines, line).pipe(Effect.asVoid), 0),
      ),
      Effect.scoped,
    );
    const record = JSON.parse(yield* Queue.take(lines));
    assert.equal(record.activationStartMs, 0);
    assert.deepEqual(record.phases, [{ name: "activation", ms: 2000 }]);
  }).pipe(Effect.scoped),
);
