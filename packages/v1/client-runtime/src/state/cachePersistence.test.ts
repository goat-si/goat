import { expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Queue from "effect/Queue";
import * as TestClock from "effect/testing/TestClock";
import { requestCachePersistenceFlush, runCachePersistence } from "./cachePersistence.ts";

it.effect("limits steady writes to the requested interval", () => Effect.gen(function* () {
  const queue = yield* Queue.sliding<number>(1);
  const saved: number[] = [];
  yield* runCachePersistence(queue, (value) => Effect.sync(() => { saved.push(value); }), { everyMs: 30_000 }).pipe(Effect.forkScoped);
  for (let i = 0; i < 120; i++) {
    yield* Queue.offer(queue, i);
    yield* TestClock.adjust("1 second");
  }
  expect(saved.length).toBe(4);
}));

it.effect("flushes the latest pending value immediately", () => Effect.gen(function* () {
  const queue = yield* Queue.sliding<number>(1);
  const saved: number[] = [];
  yield* runCachePersistence(queue, (value) => Effect.sync(() => { saved.push(value); })).pipe(Effect.forkScoped);
  yield* Queue.offer(queue, 1);
  yield* TestClock.adjust("1 second");
  yield* Queue.offer(queue, 2);
  yield* Queue.offer(queue, 3);
  yield* Effect.sync(() => requestCachePersistenceFlush());
  yield* Effect.yieldNow;
  expect(saved).toEqual([1, 3]);
}));

it.effect("keeps the default interval at ten seconds", () => Effect.gen(function* () {
  const queue = yield* Queue.sliding<number>(1);
  const saved: number[] = [];
  yield* runCachePersistence(queue, (value) => Effect.sync(() => { saved.push(value); })).pipe(Effect.forkScoped);
  for (let i = 0; i < 120; i++) {
    yield* Queue.offer(queue, i);
    yield* TestClock.adjust("1 second");
  }
  expect(saved.length).toBe(12);
}));
